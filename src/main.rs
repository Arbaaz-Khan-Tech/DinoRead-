//! DinoReads — side-by-side translation for any window on Linux.

mod app;
mod capture;
mod doc;
mod fold;
mod langs;
mod library;
mod ocr;
mod popup;
mod prefs;
mod reader;
mod selector;
mod settings;
mod split;
mod store;
mod style;
mod system;
mod translate;
mod tray;
mod worker;
mod x11;

use gtk::glib;
use std::io::{IsTerminal, Read};

const HELP: &str = "DinoReads — translate text in any window, side by side.

USAGE
  dinoreads [FILE…]           open the reader (and files: PDF, DOCX, ODT, HTML, TXT, SRT, images)
  dinoreads --selection, -s   translate the selected text in a popup
  dinoreads --ocr, -o         pick a screen area, read it (OCR) and translate it side by side
  dinoreads --cursor, -w      translate the line of text under the mouse
  dinoreads --split           split screen: pick a screen, its translation is docked next to it, live
  dinoreads --split-stop      stop split screen
  dinoreads --clipboard, -c   translate the clipboard in the reader
  dinoreads --reader, -r      show the reader       --library, -l   show highlights & vocabulary
  dinoreads --prefs, -p       preferences           --watch[=on|off] auto-translate any selected text
  dinoreads --background, -b  start in the tray     --quit, -q       stop the running instance

COMMAND LINE (no window)
  dinoreads -t \"Bonjour le monde\" [--to en] [--from fr]
  echo \"Hallo Welt\" | dinoreads -t - --to es
  dinoreads --ocr-file image.png [--to en]     OCR an image and translate it
  dinoreads --setup-shortcuts | --remove-shortcuts   GNOME keyboard shortcuts
  dinoreads --autostart=on|off                  start in the tray at login
  dinoreads --langs                              list language codes
";

fn arg_value(args: &[String], names: &[&str]) -> Option<String> {
    for (i, a) in args.iter().enumerate() {
        for n in names {
            if a == n {
                return args.get(i + 1).cloned();
            }
            if let Some(v) = a.strip_prefix(&format!("{n}=")) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Print to stdout; a closed pipe (e.g. `| head`) ends the program quietly instead of panicking.
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        if writeln!(std::io::stdout(), $($t)*).is_err() {
            std::process::exit(0);
        }
    }};
}

/// Commands that run in the terminal without starting the GUI.
fn cli(args: &[String]) -> Option<glib::ExitCode> {
    let has = |n: &str| args.iter().skip(1).any(|a| a == n);
    if has("-h") || has("--help") {
        out!("{HELP}");
        return Some(glib::ExitCode::SUCCESS);
    }
    if has("-V") || has("--version") {
        out!("dinoreads {}", env!("CARGO_PKG_VERSION"));
        return Some(glib::ExitCode::SUCCESS);
    }
    if has("--langs") {
        for (c, n, t) in langs::LANGS {
            out!("{c:<6} {n:<24} {}", if t.is_empty() { "-" } else { t });
        }
        return Some(glib::ExitCode::SUCCESS);
    }
    if has("--setup-shortcuts") {
        return Some(match system::install_shortcuts() {
            Ok(list) => {
                out!("GNOME shortcuts added:\n{list}");
                glib::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Could not add shortcuts: {e}");
                glib::ExitCode::FAILURE
            }
        });
    }
    if has("--remove-shortcuts") {
        return Some(match system::remove_shortcuts() {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        });
    }
    // test helper: place a window like split screen does (dinoreads --debug-tile XID X Y W H)
    if let Some(i) = args.iter().position(|a| a == "--debug-tile") {
        let n: Vec<i64> = args.iter().skip(i + 1).take(5).filter_map(|v| i64::from_str_radix(v.trim_start_matches("0x"), if v.starts_with("0x") { 16 } else { 10 }).ok()).collect();
        if n.len() == 5 {
            x11::tile(n[0] as u32, (n[1] as i32, n[2] as i32, n[3] as i32, n[4] as i32));
            return Some(glib::ExitCode::SUCCESS);
        }
        return Some(glib::ExitCode::FAILURE);
    }
    if let Some(v) = arg_value(args, &["--autostart"]) {
        let r = system::set_autostart(v == "on" || v == "true" || v == "1");
        return Some(if r.is_ok() { glib::ExitCode::SUCCESS } else { glib::ExitCode::FAILURE });
    }

    let mut opts = translate::Opts::current();
    if let Some(to) = arg_value(args, &["--to"]) {
        opts.to = to;
    }
    if let Some(from) = arg_value(args, &["--from"]) {
        opts.from = from;
    }
    if let Some(engine) = arg_value(args, &["--engine"]) {
        opts.engine = engine;
    }

    if let Some(file) = arg_value(args, &["--ocr-file"]) {
        ocr::prepare_tessdata();
        let Some(img) = capture::Image::from_file(std::path::Path::new(&file)) else {
            eprintln!("Cannot read image {file}");
            return Some(glib::ExitCode::FAILURE);
        };
        let langs = arg_value(args, &["--ocr-langs"]).unwrap_or_else(ocr::choose_langs);
        return Some(match ocr::run(&img, &langs) {
            Ok(words) => {
                let paras = ocr::paragraphs(&words);
                let texts: Vec<String> = paras.iter().map(|p| p.text.clone()).collect();
                let translate = arg_value(args, &["--to"]).is_some();
                let (tr, _) = if translate { translate::translate_many(&texts, &opts) } else { (vec![], String::new()) };
                for (i, t) in texts.iter().enumerate() {
                    out!("{t}");
                    if let Some(r) = tr.get(i) {
                        match r {
                            Ok(x) => out!("  → {x}"),
                            Err(e) => out!("  ✗ {e}"),
                        }
                    }
                    out!();
                }
                translate::save_cache();
                glib::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        });
    }

    if let Some(text) = arg_value(args, &["-t", "--text"]) {
        let text = if text == "-" {
            let mut s = String::new();
            if std::io::stdin().is_terminal() {
                eprintln!("Reading text from stdin (end with Ctrl+D)…");
            }
            let _ = std::io::stdin().read_to_string(&mut s);
            s
        } else {
            text
        };
        let paras = doc::split_paragraphs(&text);
        let (res, det) = translate::translate_many(&paras, &opts);
        let mut ok = true;
        for r in &res {
            match r {
                Ok(t) => out!("{t}\n"),
                Err(e) => {
                    ok = false;
                    eprintln!("error: {e}");
                }
            }
        }
        if !det.is_empty() && has("--verbose") {
            eprintln!("[{} → {}]", langs::name(&det), langs::name(&opts.to));
        }
        translate::save_cache();
        return Some(if ok { glib::ExitCode::SUCCESS } else { glib::ExitCode::FAILURE });
    }
    None
}

fn main() -> glib::ExitCode {
    std::panic::set_hook({
        let default = std::panic::take_hook();
        Box::new(move |info| {
            let msg = format!("[{}] dinoreads panic: {info}\n", settings::now());
            let path = settings::cache_dir().join("crash.log");
            let _ = std::fs::create_dir_all(settings::cache_dir());
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = std::io::Write::write_all(&mut f, msg.as_bytes());
            }
            default(info);
        })
    });

    let args: Vec<String> = std::env::args().collect();
    settings::migrate_legacy();
    if let Some(code) = cli(&args) {
        return code;
    }
    // On Wayland, run through XWayland (if allowed) so reading the selection of other apps and
    // placing the popup next to the mouse work.
    if settings::get().prefer_x11
        && settings::is_wayland_session()
        && std::env::var_os("DISPLAY").is_some()
        && std::env::var_os("GDK_BACKEND").is_none()
    {
        std::env::set_var("GDK_BACKEND", "x11");
    }
    app::run(&args)
}
