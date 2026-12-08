//! Library window: every saved highlight and bookmark (grouped by document),
//! the vocabulary list (exportable for Anki) and the translation history.

use crate::store::{self, Highlight, Vocab};
use crate::{app, langs, system};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub struct Library {
    win: gtk::Window,
    hl_list: gtk::ListBox,
    hl_search: gtk::SearchEntry,
    vocab_list: gtk::ListBox,
    vocab_search: gtk::SearchEntry,
    hist_list: gtk::ListBox,
    note_timers: RefCell<std::collections::HashMap<u64, glib::SourceId>>,
    dirty: std::cell::Cell<bool>,
}

thread_local! {
    static LIB: RefCell<Option<Rc<Library>>> = const { RefCell::new(None) };
    static DIALOG: RefCell<Option<gtk::FileChooserNative>> = const { RefCell::new(None) };
}

pub fn show() {
    let lib = LIB.with(|l| l.borrow().clone()).unwrap_or_else(|| {
        let l = Library::new();
        LIB.with(|c| *c.borrow_mut() = Some(l.clone()));
        l
    });
    lib.refresh();
    lib.win.present();
}

/// Store changed: refresh if visible (debounced).
pub fn changed() {
    if let Some(l) = LIB.with(|l| l.borrow().clone()) {
        if l.win.is_visible() && !l.dirty.replace(true) {
            let l2 = l.clone();
            glib::idle_add_local_once(move || {
                l2.dirty.set(false);
                l2.refresh();
            });
        }
    }
}

fn date(ts: i64) -> String {
    glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| d.format("%Y-%m-%d %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn label(text: &str, css: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_xalign(0.0);
    l.set_selectable(true);
    for c in css {
        l.add_css_class(c);
    }
    l
}

fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_tooltip_text(Some(tip));
    b.set_valign(gtk::Align::Start);
    b
}

fn clear(lb: &gtk::ListBox) {
    while let Some(c) = lb.first_child() {
        lb.remove(&c);
    }
}

fn csv(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

impl Library {
    fn new() -> Rc<Library> {
        let win = gtk::Window::builder().title("DinoReads — Library").default_width(920).default_height(680).build();
        if let Some(app) = app::application() {
            win.set_application(Some(&app));
        }
        win.set_hide_on_close(true);
        win.set_icon_name(Some("dinoreads"));
        win.connect_hide(|_| app::maybe_quit());

        let stack = gtk::Stack::new();
        let switcher = gtk::StackSwitcher::new();
        switcher.set_stack(Some(&stack));
        let header = gtk::HeaderBar::new();
        header.set_title_widget(Some(&switcher));
        let export_menu = gio::Menu::new();
        export_menu.append(Some("Highlights as Markdown…"), Some("lib.export-hl"));
        export_menu.append(Some("Vocabulary as CSV (Anki, spreadsheets)…"), Some("lib.export-vocab"));
        let export = gtk::MenuButton::new();
        export.set_icon_name("document-save-as-symbolic");
        export.set_tooltip_text(Some("Export"));
        export.set_menu_model(Some(&export_menu));
        header.pack_end(&export);
        win.set_titlebar(Some(&header));

        let page = |search: Option<&gtk::SearchEntry>, list: &gtk::ListBox, extra: Option<&gtk::Widget>| -> gtk::Box {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
            b.set_margin_top(8);
            b.set_margin_start(8);
            b.set_margin_end(8);
            let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            if let Some(s) = search {
                s.set_hexpand(true);
                top.append(s);
            }
            if let Some(e) = extra {
                top.append(e);
            }
            b.append(&top);
            list.set_selection_mode(gtk::SelectionMode::None);
            list.add_css_class("boxed-list");
            let sc = gtk::ScrolledWindow::new();
            sc.set_vexpand(true);
            sc.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            sc.set_child(Some(list));
            b.append(&sc);
            b
        };

        let hl_search = gtk::SearchEntry::new();
        hl_search.set_placeholder_text(Some("Search highlights, notes and documents"));
        let hl_list = gtk::ListBox::new();
        stack.add_titled(&page(Some(&hl_search), &hl_list, None), Some("hl"), "Highlights");

        let vocab_search = gtk::SearchEntry::new();
        vocab_search.set_placeholder_text(Some("Search words"));
        let vocab_list = gtk::ListBox::new();
        stack.add_titled(&page(Some(&vocab_search), &vocab_list, None), Some("vocab"), "Vocabulary");

        let hist_list = gtk::ListBox::new();
        let clear_btn = gtk::Button::with_label("Clear history");
        clear_btn.set_hexpand(false);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let extra = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        extra.set_hexpand(true);
        extra.append(&spacer);
        extra.append(&clear_btn);
        stack.add_titled(&page(None, &hist_list, Some(extra.upcast_ref())), Some("hist"), "History");
        win.set_child(Some(&stack));

        let lib = Rc::new(Library {
            win,
            hl_list,
            hl_search,
            vocab_list,
            vocab_search,
            hist_list,
            note_timers: Default::default(),
            dirty: Default::default(),
        });
        clear_btn.connect_clicked(|_| store::clear_history());
        let me = lib.clone();
        lib.hl_search.connect_search_changed(move |_| me.refresh());
        let me = lib.clone();
        lib.vocab_search.connect_search_changed(move |_| me.refresh());

        let group = gio::SimpleActionGroup::new();
        let a = gio::SimpleAction::new("export-hl", None);
        let me = lib.clone();
        a.connect_activate(move |_, _| me.export_highlights());
        group.add_action(&a);
        let a = gio::SimpleAction::new("export-vocab", None);
        let me = lib.clone();
        a.connect_activate(move |_, _| me.export_vocab());
        group.add_action(&a);
        lib.win.insert_action_group("lib", Some(&group));
        lib
    }

    fn refresh(self: &Rc<Self>) {
        self.fill_highlights();
        self.fill_vocab();
        self.fill_history();
    }

    fn fill_highlights(self: &Rc<Self>) {
        clear(&self.hl_list);
        let q = crate::fold::fold_str(self.hl_search.text().trim());
        let mut all = store::highlights();
        all.sort_by(|a, b| a.doc_title.cmp(&b.doc_title).then(a.doc_key.cmp(&b.doc_key)).then(a.para.cmp(&b.para)));
        let matches = |h: &Highlight| {
            q.is_empty()
                || [&h.text, &h.translation, &h.note, &h.doc_title].iter().any(|s| crate::fold::fold_str(s).contains(&q))
        };
        let mut last_doc = String::new();
        let mut n = 0;
        for h in all.into_iter().filter(|h| matches(h)) {
            if h.doc_key != last_doc {
                last_doc = h.doc_key.clone();
                let head = gtk::Label::new(Some(if h.doc_title.is_empty() { "Untitled" } else { &h.doc_title }));
                head.set_xalign(0.0);
                head.add_css_class("sr-doc-header");
                let row = gtk::ListBoxRow::new();
                row.set_activatable(false);
                row.set_child(Some(&head));
                self.hl_list.append(&row);
            }
            self.hl_list.append(&self.highlight_row(h));
            n += 1;
        }
        if n == 0 {
            let l = label(
                if q.is_empty() {
                    "No highlights yet.\n\nIn the reader, select text and press Ctrl+H (or right-click → Highlight), or click ☆ to bookmark a paragraph."
                } else {
                    "Nothing matches your search."
                },
                &["sr-dim"],
            );
            l.set_margin_top(30);
            l.set_justify(gtk::Justification::Center);
            l.set_xalign(0.5);
            self.hl_list.append(&l);
        }
    }

    fn highlight_row(self: &Rc<Self>, h: Highlight) -> gtk::ListBoxRow {
        let row = gtk::ListBoxRow::new();
        row.set_activatable(false);
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        b.add_css_class("sr-lib-row");
        let sw = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sw.add_css_class("sr-swatch");
        sw.add_css_class(if h.side == "para" { "bookmark" } else { &h.color });
        b.append(&sw);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        col.set_hexpand(true);
        let text: String = h.text.chars().take(1200).collect();
        col.append(&label(&text, &[]));
        if !h.translation.is_empty() {
            let tr: String = h.translation.chars().take(1200).collect();
            col.append(&label(&tr, &["sr-dim"]));
        }
        let note = gtk::Entry::new();
        note.set_placeholder_text(Some("Add a note…"));
        note.set_text(&h.note);
        let id = h.id;
        let me = self.clone();
        note.connect_changed(move |e| {
            let text = e.text().to_string();
            if let Some(t) = me.note_timers.borrow_mut().remove(&id) {
                t.remove();
            }
            let me2 = me.clone();
            let t = glib::timeout_add_local_once(Duration::from_millis(600), move || {
                me2.note_timers.borrow_mut().remove(&id);
                // updating the store refreshes lists; keep focus in this entry by skipping our refresh
                me2.dirty.set(true);
                store::update_highlight(id, |h| h.note = text);
                me2.dirty.set(false);
            });
            me.note_timers.borrow_mut().insert(id, t);
        });
        col.append(&note);
        let kind = if h.side == "para" { "Bookmark" } else if h.side == "trans" { "Translation" } else { "Original" };
        col.append(&label(&format!("{kind} · paragraph {} · {}", h.para + 1, date(h.created)), &["sr-dim", "sr-small"]));
        b.append(&col);

        let btns = gtk::Box::new(gtk::Orientation::Vertical, 2);
        if !h.doc_path.is_empty() {
            let open = icon_button("document-open-symbolic", "Open the document at this place");
            let (path, para) = (h.doc_path.clone(), h.para);
            open.connect_clicked(move |_| crate::reader::get().open_at(&path, para));
            if !std::path::Path::new(&h.doc_path).exists() {
                open.set_sensitive(false);
                open.set_tooltip_text(Some("The file was moved or deleted"));
            }
            btns.append(&open);
        }
        let copy = icon_button("edit-copy-symbolic", "Copy text and translation");
        let content = if h.translation.is_empty() { h.text.clone() } else { format!("{}\n\n{}", h.text, h.translation) };
        let w = self.win.clone();
        copy.connect_clicked(move |_| w.clipboard().set_text(&content));
        btns.append(&copy);
        let del = icon_button("user-trash-symbolic", "Delete");
        del.connect_clicked(move |_| store::remove_highlight(id));
        btns.append(&del);
        b.append(&btns);
        row.set_child(Some(&b));
        row
    }

    fn fill_vocab(self: &Rc<Self>) {
        clear(&self.vocab_list);
        let q = crate::fold::fold_str(self.vocab_search.text().trim());
        let mut all = store::vocab();
        all.sort_by(|a, b| b.created.cmp(&a.created));
        let mut n = 0;
        for v in all.into_iter().filter(|v| {
            q.is_empty() || [&v.word, &v.translation, &v.context].iter().any(|s| crate::fold::fold_str(s).contains(&q))
        }) {
            self.vocab_list.append(&self.vocab_row(v));
            n += 1;
        }
        if n == 0 {
            let l = label(
                "No words saved yet.\n\nSelect a word in the reader and press Ctrl+D, or click ★ in the translation popup.",
                &["sr-dim"],
            );
            l.set_margin_top(30);
            l.set_justify(gtk::Justification::Center);
            l.set_xalign(0.5);
            self.vocab_list.append(&l);
        }
    }

    fn vocab_row(&self, v: Vocab) -> gtk::ListBoxRow {
        let row = gtk::ListBoxRow::new();
        row.set_activatable(false);
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        b.add_css_class("sr-lib-row");
        let col = gtk::Box::new(gtk::Orientation::Vertical, 3);
        col.set_hexpand(true);
        let head = gtk::Label::new(None);
        head.set_xalign(0.0);
        head.set_wrap(true);
        head.set_selectable(true);
        head.set_markup(&format!(
            "<b>{}</b>  →  {}",
            glib::markup_escape_text(&v.word),
            glib::markup_escape_text(&v.translation)
        ));
        col.append(&head);
        if !v.context.is_empty() {
            let c: String = v.context.chars().take(400).collect();
            col.append(&label(&c, &["sr-dim", "sr-small"]));
        }
        col.append(&label(
            &format!("{} → {} · {}", langs::name(&v.from), langs::name(&v.to), date(v.created)),
            &["sr-dim", "sr-small"],
        ));
        b.append(&col);
        let speak = icon_button("audio-volume-high-symbolic", "Listen");
        let (word, from) = (v.word.clone(), v.from.clone());
        speak.connect_clicked(move |_| system::speak(&word, &from));
        b.append(&speak);
        let id = v.id;
        let del = icon_button("user-trash-symbolic", "Delete");
        del.connect_clicked(move |_| store::remove_vocab(id));
        b.append(&del);
        row.set_child(Some(&b));
        row
    }

    fn fill_history(&self) {
        clear(&self.hist_list);
        let all = store::history();
        if all.is_empty() {
            let l = label("Translations from the popup appear here.", &["sr-dim"]);
            l.set_margin_top(30);
            l.set_xalign(0.5);
            self.hist_list.append(&l);
        }
        for h in all.into_iter().take(300) {
            let row = gtk::ListBoxRow::new();
            row.set_activatable(false);
            let b = gtk::Box::new(gtk::Orientation::Vertical, 3);
            b.add_css_class("sr-lib-row");
            let t: String = h.text.chars().take(500).collect();
            let tr: String = h.translation.chars().take(500).collect();
            b.append(&label(&t, &[]));
            b.append(&label(&tr, &["sr-dim"]));
            b.append(&label(&format!("{} → {} · {}", langs::name(&h.from), langs::name(&h.to), date(h.created)), &["sr-dim", "sr-small"]));
            row.set_child(Some(&b));
            self.hist_list.append(&row);
        }
    }

    fn save_dialog(&self, name: &str, body: String) {
        let d = gtk::FileChooserNative::new(Some("Export"), Some(&self.win), gtk::FileChooserAction::Save, Some("_Save"), Some("_Cancel"));
        d.set_current_name(name);
        d.connect_response(move |d, r| {
            if r == gtk::ResponseType::Accept {
                if let Some(p) = d.file().and_then(|f| f.path()) {
                    if let Err(e) = std::fs::write(&p, body.as_bytes()) {
                        eprintln!("dinoreads: export failed: {e}");
                    }
                }
            }
            DIALOG.with(|c| c.borrow_mut().take());
        });
        d.show();
        DIALOG.with(|c| *c.borrow_mut() = Some(d));
    }

    fn export_highlights(&self) {
        let mut all = store::highlights();
        all.sort_by(|a, b| a.doc_title.cmp(&b.doc_title).then(a.para.cmp(&b.para)));
        let mut md = String::from("# DinoReads highlights\n");
        let mut last = String::new();
        for h in all {
            if h.doc_key != last {
                last = h.doc_key.clone();
                md.push_str(&format!("\n## {}\n\n", if h.doc_title.is_empty() { "Untitled" } else { &h.doc_title }));
            }
            md.push_str(&format!("> {}\n\n", h.text.replace('\n', "\n> ")));
            if !h.translation.is_empty() {
                md.push_str(&format!("{}\n\n", h.translation));
            }
            if !h.note.is_empty() {
                md.push_str(&format!("**Note:** {}\n\n", h.note));
            }
            md.push_str(&format!("*paragraph {} · {}*\n\n---\n\n", h.para + 1, date(h.created)));
        }
        self.save_dialog("dinoreads-highlights.md", md);
    }

    fn export_vocab(&self) {
        let mut s = String::from("word,translation,context,from,to\n");
        for v in store::vocab() {
            s.push_str(&format!("{},{},{},{},{}\n", csv(&v.word), csv(&v.translation), csv(&v.context), csv(&v.from), csv(&v.to)));
        }
        self.save_dialog("dinoreads-vocabulary.csv", s);
    }
}
