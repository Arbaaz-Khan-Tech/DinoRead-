//! Small translation popup shown next to the mouse: for selected text, the line under
//! the mouse, or automatically whenever text gets selected (watch mode).

use crate::{app, langs, settings, store, system, translate, worker, x11};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Opened by a shortcut: takes focus, Esc or clicking elsewhere closes it.
    Focus,
    /// Opened by watch mode: doesn't steal focus, hides itself after a while.
    Passive,
}

#[derive(Default)]
struct St {
    text: String,
    word: String,
    detected: String,
    translation: String,
    word_translation: String,
    req: u64,
    mode: Option<Mode>,
    anchor: Option<(i32, i32)>,
    hide: Option<glib::SourceId>,
    hovered: bool,
    was_active: bool,
    typed: bool,
}

pub struct Popup {
    win: gtk::Window,
    head: gtk::Label,
    spinner: gtk::Spinner,
    to_dd: gtk::DropDown,
    pin: gtk::ToggleButton,
    orig: gtk::Label,
    trans: gtk::Label,
    word: gtk::Label,
    dict: gtk::Box,
    status: gtk::Label,
    st: RefCell<St>,
}

thread_local! {
    static POPUP: RefCell<Option<Rc<Popup>>> = const { RefCell::new(None) };
}

pub fn get() -> Rc<Popup> {
    if let Some(p) = POPUP.with(|p| p.borrow().clone()) {
        return p;
    }
    let p = Popup::new();
    POPUP.with(|c| *c.borrow_mut() = Some(p.clone()));
    p
}

fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.add_css_class("flat");
    b.set_tooltip_text(Some(tip));
    b
}

fn para_label(css: &str) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_xalign(0.0);
    l.set_selectable(true);
    l.set_max_width_chars(54);
    l.set_width_chars(36);
    l.add_css_class(css);
    l
}

impl Popup {
    fn new() -> Rc<Popup> {
        let win = gtk::Window::builder().title("DinoReads").decorated(false).resizable(false).build();
        win.add_css_class("sr-popup");
        win.set_hide_on_close(true);
        if let Some(app) = app::application() {
            win.set_application(Some(&app));
        }

        let head = gtk::Label::new(Some("Translating…"));
        head.add_css_class("sr-dim");
        head.add_css_class("sr-small");
        head.set_xalign(0.0);
        head.set_hexpand(true);
        head.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let spinner = gtk::Spinner::new();
        let names: Vec<&str> = langs::LANGS.iter().map(|l| l.1).collect();
        let to_dd = gtk::DropDown::from_strings(&names);
        to_dd.set_tooltip_text(Some("Translate to"));
        to_dd.set_valign(gtk::Align::Center);
        let speak = icon_button("audio-volume-high-symbolic", "Listen to the original");
        let copy = icon_button("edit-copy-symbolic", "Copy the translation");
        let save = icon_button("starred-symbolic", "Save to vocabulary");
        let open = icon_button("view-dual-symbolic", "Open in the side-by-side reader");
        let pin = gtk::ToggleButton::new();
        pin.set_icon_name("view-pin-symbolic");
        pin.add_css_class("flat");
        pin.set_tooltip_text(Some("Keep open"));
        let close = icon_button("window-close-symbolic", "Close (Esc)");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        header.add_css_class("sr-popup-head");
        for w in [head.upcast_ref::<gtk::Widget>(), spinner.upcast_ref(), to_dd.upcast_ref(), speak.upcast_ref(), copy.upcast_ref(), save.upcast_ref(), open.upcast_ref(), pin.upcast_ref(), close.upcast_ref()] {
            header.append(w);
        }
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&header));

        let orig = para_label("sr-popup-orig");
        orig.set_lines(6);
        orig.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let trans = para_label("sr-popup-trans");
        let word = para_label("sr-small");
        word.set_visible(false);
        let dict = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let status = para_label("sr-dim");
        status.add_css_class("sr-small");
        status.set_visible(false);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        body.set_margin_start(12);
        body.set_margin_end(12);
        body.set_margin_top(6);
        body.set_margin_bottom(12);
        for w in [orig.upcast_ref::<gtk::Widget>(), trans.upcast_ref(), word.upcast_ref(), dict.upcast_ref(), status.upcast_ref()] {
            body.append(w);
        }
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(420);
        scroller.set_child(Some(&body));

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        outer.set_size_request(440, -1);
        outer.append(&handle);
        outer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        outer.append(&scroller);
        win.set_child(Some(&outer));

        let p = Rc::new(Popup { win, head, spinner, to_dd, pin, orig, trans, word, dict, status, st: RefCell::new(St::default()) });
        p.sync_target();

        // --- signals
        let me = p.clone();
        close.connect_clicked(move |_| me.hide());
        let me = p.clone();
        speak.connect_clicked(move |_| {
            let st = me.st.borrow();
            let lang = if st.detected.is_empty() { settings::get().source_lang } else { st.detected.clone() };
            let text = if st.word.is_empty() { st.text.clone() } else { st.word.clone() };
            system::speak(&text, &lang);
        });
        let me = p.clone();
        copy.connect_clicked(move |_| {
            let t = me.st.borrow().translation.clone();
            if !t.is_empty() {
                me.win.clipboard().set_text(&t);
                me.note("Translation copied.");
            }
        });
        let me = p.clone();
        save.connect_clicked(move |_| me.save_vocab());
        let me = p.clone();
        open.connect_clicked(move |_| {
            let text = me.st.borrow().text.clone();
            me.hide();
            crate::reader::get().load_text("Selection", &text);
        });
        let me = p.clone();
        p.pin.connect_toggled(move |b| {
            if b.is_active() {
                me.cancel_hide();
            }
        });
        let me = p.clone();
        p.to_dd.connect_selected_notify(move |dd| {
            let Some(l) = langs::LANGS.get(dd.selected() as usize) else { return };
            if settings::get().target_lang == l.0 {
                return;
            }
            settings::update(|s| s.target_lang = l.0.to_string());
            app::settings_changed();
            me.retranslate();
        });

        let keys = gtk::EventControllerKey::new();
        let me = p.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                me.hide();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        p.win.add_controller(keys);

        let motion = gtk::EventControllerMotion::new();
        let me = p.clone();
        motion.connect_enter(move |_, _, _| {
            me.st.borrow_mut().hovered = true;
            me.cancel_hide();
        });
        let me = p.clone();
        motion.connect_leave(move |_| {
            me.st.borrow_mut().hovered = false;
            me.schedule_hide();
        });
        p.win.add_controller(motion);

        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = p.clone();
        click.connect_pressed(move |_, _, _, _| {
            // interacting with a passive popup makes it a normal one
            me.st.borrow_mut().mode = Some(Mode::Focus);
            me.cancel_hide();
        });
        p.win.add_controller(click);

        let me = p.clone();
        p.win.connect_is_active_notify(move |w| {
            if w.is_active() {
                me.st.borrow_mut().was_active = true;
                return;
            }
            let me2 = me.clone();
            glib::timeout_add_local_once(Duration::from_millis(250), move || {
                let leave = {
                    let st = me2.st.borrow();
                    st.was_active && st.mode == Some(Mode::Focus)
                };
                if leave && !me2.win.is_active() && !me2.pin.is_active() && me2.win.is_visible() {
                    me2.hide();
                }
            });
        });

        let me = p.clone();
        p.win.connect_realize(move |w| me.on_realize(w));
        p.win.connect_hide(|_| app::maybe_quit());
        p
    }

    fn sync_target(&self) {
        if let Some(i) = langs::index_of(&settings::get().target_lang) {
            if self.to_dd.selected() != i as u32 {
                self.to_dd.set_selected(i as u32);
            }
        }
    }

    fn x11_surface(&self) -> Option<gdk4_x11::X11Surface> {
        self.win.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok())
    }

    fn on_realize(&self, _w: &gtk::Window) {
        if let Some(xs) = self.x11_surface() {
            let mut st = self.st.borrow_mut();
            if !st.typed {
                st.typed = true;
                x11::set_utility(xs.xid() as u32);
                xs.set_skip_taskbar_hint(true);
                xs.set_skip_pager_hint(true);
            }
        }
    }

    /// Translate `text` and show the result. `word` = the word under the mouse (cursor mode).
    pub fn show(self: &Rc<Self>, text: &str, mode: Mode, word: Option<String>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            st.req += 1;
            st.text = text.clone();
            st.word = word.clone().unwrap_or_default();
            st.translation.clear();
            st.word_translation.clear();
            st.detected.clear();
            // a passive popup never downgrades an open interactive one
            st.mode = if mode == Mode::Passive && st.mode == Some(Mode::Focus) && self.win.is_visible() {
                Some(Mode::Focus)
            } else {
                Some(mode)
            };
            st.anchor = if x11::full_access() { x11::pointer() } else { None };
        }
        self.sync_target();
        let shown: String = text.chars().take(1500).collect();
        self.orig.set_text(&shown);
        self.orig.set_visible(true);
        self.trans.set_text("");
        self.word.set_visible(false);
        self.status.set_visible(false);
        self.clear_dict();
        self.head.set_text("Translating…");
        self.spinner.start();
        self.present(mode);
        self.translate();
    }

    /// Show a plain message (no translation).
    pub fn message(self: &Rc<Self>, title: &str, body: &str) {
        {
            let mut st = self.st.borrow_mut();
            st.req += 1;
            st.text.clear();
            st.translation.clear();
            st.mode = Some(Mode::Focus);
            st.anchor = if x11::full_access() { x11::pointer() } else { None };
        }
        self.head.set_text(title);
        self.spinner.stop();
        self.orig.set_visible(false);
        self.trans.set_text(body);
        self.word.set_visible(false);
        self.status.set_visible(false);
        self.clear_dict();
        self.present(Mode::Focus);
    }

    fn retranslate(self: &Rc<Self>) {
        if self.st.borrow().text.is_empty() {
            return;
        }
        self.st.borrow_mut().req += 1;
        self.spinner.start();
        self.head.set_text("Translating…");
        self.translate();
    }

    fn translate(self: &Rc<Self>) {
        let (req, text, word) = {
            let st = self.st.borrow();
            (st.req, st.text.clone(), st.word.clone())
        };
        let opts = translate::Opts::current();
        let me = self.clone();
        worker::run(
            move || {
                let t = translate::translate(&text, &opts);
                let w = (!word.is_empty() && word != text).then(|| translate::translate(&word, &opts));
                (t, w, opts)
            },
            move |(t, w, opts)| me.on_result(req, t, w, &opts),
        );
    }

    fn on_result(
        self: &Rc<Self>,
        req: u64,
        t: Result<translate::Translation, String>,
        w: Option<Result<translate::Translation, String>>,
        opts: &translate::Opts,
    ) {
        if self.st.borrow().req != req {
            return;
        }
        self.spinner.stop();
        match t {
            Ok(t) => {
                let det = if t.detected.is_empty() { opts.from.clone() } else { t.detected.clone() };
                self.head.set_text(&format!("{} → {}", langs::name(&det), langs::name(&opts.to)));
                self.trans.set_text(&t.text);
                let text = {
                    let mut st = self.st.borrow_mut();
                    st.detected = det.clone();
                    st.translation = t.text.clone();
                    st.text.clone()
                };
                store::add_history(&text, &t.text, &det, &opts.to);
                let mut dict = t.dict.clone();
                if let Some(Ok(wt)) = &w {
                    let word = self.st.borrow().word.clone();
                    self.word.set_markup(&format!(
                        "<b>{}</b>  →  {}",
                        glib::markup_escape_text(&word),
                        glib::markup_escape_text(&wt.text)
                    ));
                    self.word.set_visible(true);
                    self.st.borrow_mut().word_translation = wt.text.clone();
                    dict = wt.dict.clone();
                }
                self.show_dict(&dict);
            }
            Err(e) => {
                self.head.set_text("Translation failed");
                self.trans.set_text("");
                self.note(&format!("{e}\nCheck your internet connection, or pick another engine in Preferences."));
            }
        }
        self.schedule_hide();
    }

    fn clear_dict(&self) {
        while let Some(c) = self.dict.first_child() {
            self.dict.remove(&c);
        }
    }

    fn show_dict(&self, dict: &[(String, Vec<String>)]) {
        self.clear_dict();
        for (pos, terms) in dict.iter().take(5) {
            let l = gtk::Label::new(None);
            l.set_wrap(true);
            l.set_xalign(0.0);
            l.set_selectable(true);
            l.add_css_class("sr-small");
            l.set_markup(&format!(
                "<i>{}</i>  {}",
                glib::markup_escape_text(pos),
                glib::markup_escape_text(&terms.join(", "))
            ));
            self.dict.append(&l);
        }
    }

    fn note(&self, msg: &str) {
        self.status.set_text(msg);
        self.status.set_visible(true);
    }

    fn save_vocab(&self) {
        let st = self.st.borrow();
        if st.translation.is_empty() {
            return;
        }
        let (word, tr, ctx) = if !st.word.is_empty() && !st.word_translation.is_empty() {
            (st.word.clone(), st.word_translation.clone(), st.text.clone())
        } else {
            (st.text.chars().take(300).collect(), st.translation.clone(), String::new())
        };
        let to = settings::get().target_lang;
        let added = store::add_vocab(store::Vocab {
            word: word.clone(),
            translation: tr,
            from: st.detected.clone(),
            to,
            context: ctx,
            ..Default::default()
        });
        drop(st);
        self.note(if added { "Saved to your vocabulary (Library → Vocabulary)." } else { "Already in your vocabulary." });
    }

    fn present(self: &Rc<Self>, mode: Mode) {
        self.cancel_hide();
        if !self.win.is_realized() {
            WidgetExt::realize(&self.win);
        }
        if let Some(xs) = self.x11_surface() {
            match mode {
                Mode::Passive if !self.win.is_visible() => xs.set_user_time(0),
                Mode::Passive => {}
                Mode::Focus => xs.set_user_time(gdk4_x11::x11_get_server_time(&xs)),
            }
        }
        if mode == Mode::Passive && self.win.is_visible() {
            // already showing: just update content and position
        } else {
            self.st.borrow_mut().was_active = false;
            self.win.present();
        }
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(30), move || me.place());
    }

    fn place(&self) {
        let Some(xs) = self.x11_surface() else { return };
        let Some((px, py)) = self.st.borrow().anchor else { return };
        let (sw, sh) = x11::screen_size().unwrap_or((1920, 1080));
        let w = self.win.width().max(440);
        let h = self.win.height().max(160);
        let mut x = px + 16;
        let mut y = py + 22;
        if x + w > sw - 8 {
            x = (px - w - 16).max(8);
        }
        if y + h > sh - 8 {
            y = (py - h - 16).max(8);
        }
        let xid = xs.xid() as u32;
        x11::move_window(xid, x, y);
        x11::set_above(xid);
    }

    pub fn hide(&self) {
        self.cancel_hide();
        self.st.borrow_mut().req += 1;
        self.spinner.stop();
        self.win.set_visible(false);
    }

    fn cancel_hide(&self) {
        if let Some(id) = self.st.borrow_mut().hide.take() {
            id.remove();
        }
    }

    fn schedule_hide(self: &Rc<Self>) {
        self.cancel_hide();
        let secs = settings::get().popup_seconds;
        let st = self.st.borrow();
        if st.mode != Some(Mode::Passive) || st.hovered || secs == 0 || self.pin.is_active() {
            return;
        }
        drop(st);
        let me = self.clone();
        let id = glib::timeout_add_local_once(Duration::from_secs(secs as u64), move || {
            me.st.borrow_mut().hide = None;
            me.hide();
        });
        self.st.borrow_mut().hide = Some(id);
    }
}
