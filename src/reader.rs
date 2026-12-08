//! The side-by-side reader: original and translation aligned paragraph by paragraph,
//! translated lazily as you scroll, with search, highlights, bookmarks, vocabulary,
//! export and a live mode for screen areas.

use crate::doc::{self, Doc, Source};
use crate::fold::{self, Folded};
use crate::store::{self, Highlight};
use crate::{app, langs, ocr, popup, settings, style, system, translate, worker, x11};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Side {
    Orig,
    Trans,
}

impl Side {
    fn key(self) -> &'static str {
        match self {
            Side::Orig => "orig",
            Side::Trans => "trans",
        }
    }
}

struct P {
    orig: String,
    orig_f: Folded,
    trans: Option<String>,
    trans_f: Option<Folded>,
    pending: bool,
    err: Option<String>,
    /// position on screen (documents read from the screen)
    rect: Option<(i32, i32, i32, i32)>,
}

impl P {
    fn new(t: &str, rect: Option<(i32, i32, i32, i32)>) -> P {
        P { orig: t.to_string(), orig_f: fold::fold(t), trans: None, trans_f: None, pending: false, err: None, rect }
    }
    fn needs(&self) -> bool {
        self.trans.is_none() && !self.pending && self.err.is_none()
    }
    fn settled(&self) -> bool {
        self.trans.is_some() || self.err.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
struct M {
    para: usize,
    side: Side,
    s: usize,
    e: usize,
}

#[derive(Default)]
struct Find {
    q: String,
    matches: Vec<M>,
    cur: Option<usize>,
    paras: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Export {
    Markdown,
    Text,
    Copy,
}

/// Split-screen session: the screen area being translated and where the panel sits.
struct Split {
    orig: (i32, i32, i32, i32),
    panel: (i32, i32, i32, i32),
    restore_original: bool,
    name: String,
    warned: bool,
}

#[derive(Default)]
struct State {
    doc: Option<Doc>,
    paras: Vec<P>,
    gen: u64,
    inflight: usize,
    pump_scheduled: bool,
    all_search: bool,
    all_user: bool,
    export: Option<Export>,
    bound: HashMap<usize, gtk::Widget>,
    current: Option<usize>,
    highlights: Vec<Highlight>,
    find: Find,
    find_timer: Option<glib::SourceId>,
    live: Option<glib::SourceId>,
    live_busy: bool,
    live_print: u64,
    /// fingerprint seen on the previous tick: OCR only once the screen stops changing
    live_pending: u64,
    split: Option<Split>,
    pointer_timer: Option<glib::SourceId>,
    jump: Option<usize>,
    detected: String,
    flash: Option<(String, glib::SourceId)>,
    busy: Option<String>,
    last_error: String,
}

pub struct Reader {
    pub win: gtk::ApplicationWindow,
    stack: gtk::Stack,
    list: gtk::ListView,
    store: gio::ListStore,
    fmodel: gtk::FilterListModel,
    filter: gtk::CustomFilter,
    match_set: Rc<RefCell<HashSet<usize>>>,
    subtitle: gtk::Label,
    status: gtk::Label,
    status_bar: gtk::Box,
    spinner: gtk::Spinner,
    from_dd: gtk::DropDown,
    to_dd: gtk::DropDown,
    search: gtk::SearchEntry,
    scope_dd: gtk::DropDown,
    count: gtk::Label,
    only: gtk::CheckButton,
    orig_btn: gtk::ToggleButton,
    hover_btn: gtk::ToggleButton,
    live_btn: gtk::ToggleButton,
    recap_btn: gtk::Button,
    split_btn: gtk::Button,
    welcome_text: gtk::TextView,
    recent_menu: gio::Menu,
    label_menu: gio::Menu,
    show_orig: Cell<bool>,
    /// split screen hides the original column for the session only (never saved)
    split_override: Cell<bool>,
    hover: Cell<bool>,
    syncing: Cell<bool>,
    st: RefCell<State>,
}

thread_local! {
    static READER: RefCell<Option<Rc<Reader>>> = const { RefCell::new(None) };
    static DIALOG: RefCell<Option<gtk::FileChooserNative>> = const { RefCell::new(None) };
}

pub fn get() -> Rc<Reader> {
    if let Some(r) = READER.with(|r| r.borrow().clone()) {
        return r;
    }
    let r = Reader::new();
    READER.with(|c| *c.borrow_mut() = Some(r.clone()));
    r.setup();
    r
}

pub fn existing() -> Option<Rc<Reader>> {
    READER.with(|r| r.borrow().clone())
}

fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tip));
    b
}

fn para_label(css: &str) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_xalign(0.0);
    l.set_yalign(0.0);
    l.set_selectable(true);
    l.set_hexpand(true);
    l.set_width_chars(12);
    l.set_max_width_chars(30);
    l.set_valign(gtk::Align::Start);
    l.add_css_class(css);
    l
}

fn row_parts(row: &gtk::Widget) -> Option<(gtk::Box, gtk::Label, gtk::Label, gtk::Button)> {
    let pair = row.first_child()?.downcast::<gtk::Box>().ok()?;
    let o = pair.first_child()?.downcast::<gtk::Label>().ok()?;
    let t = o.next_sibling()?.downcast::<gtk::Label>().ok()?;
    let star = pair.next_sibling()?.downcast::<gtk::Button>().ok()?;
    Some((pair, o, t, star))
}

fn row_index(w: &gtk::Widget) -> Option<usize> {
    let mut cur = Some(w.clone());
    while let Some(c) = cur {
        if c.has_css_class("sr-row") {
            return c.widget_name().parse().ok();
        }
        cur = c.parent();
    }
    None
}

fn char_to_byte(s: &str, c: i32) -> usize {
    s.char_indices().nth(c.max(0) as usize).map(|(i, _)| i).unwrap_or(s.len())
}

fn color_static(c: &str) -> &'static str {
    style::COLORS.iter().find(|x| x.0 == c).map(|x| x.0).unwrap_or("yellow")
}

impl Reader {
    fn new() -> Rc<Reader> {
        let s = settings::get();
        let app = app::application();
        let win = gtk::ApplicationWindow::builder().title("DinoReads").default_width(1180).default_height(800).build();
        if let Some(app) = &app {
            win.set_application(Some(app));
        }
        win.set_hide_on_close(true);
        win.set_icon_name(Some("dinoreads"));

        // ---- header bar
        let header = gtk::HeaderBar::new();
        let title_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        title_box.set_valign(gtk::Align::Center);
        let title = gtk::Label::new(Some("DinoReads"));
        title.add_css_class("title");
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("sr-dim");
        subtitle.add_css_class("sr-small");
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        subtitle.set_max_width_chars(60);
        title_box.append(&title);
        title_box.append(&subtitle);
        header.set_title_widget(Some(&title_box));

        let open_btn = icon_button("document-open-symbolic", "Open a file: PDF, DOCX, ODT, HTML, TXT, SRT, images… (Ctrl+O)");
        open_btn.set_action_name(Some("win.open"));
        let recent_menu = gio::Menu::new();
        let recent_btn = gtk::MenuButton::new();
        recent_btn.set_icon_name("document-open-recent-symbolic");
        recent_btn.set_tooltip_text(Some("Recent files"));
        recent_btn.set_menu_model(Some(&recent_menu));
        let paste_btn = icon_button("edit-paste-symbolic", "Translate the text in the clipboard (Ctrl+Shift+V)");
        paste_btn.set_action_name(Some("win.paste"));
        let ocr_btn = icon_button("camera-photo-symbolic", "Read text from the screen (OCR)  ·  Super+Alt+O");
        ocr_btn.set_action_name(Some("app.ocr"));
        header.pack_start(&open_btn);
        header.pack_start(&recent_btn);
        header.pack_start(&paste_btn);
        header.pack_start(&ocr_btn);
        let split_start = icon_button("view-dual-symbolic", "Split screen: translate a whole screen next to it  ·  Super+Alt+P");
        split_start.set_action_name(Some("app.split"));
        header.pack_start(&split_start);

        let menu = gio::Menu::new();
        let sec = gio::Menu::new();
        sec.append(Some("Export bilingual Markdown…"), Some("win.export::md"));
        sec.append(Some("Export translation as text…"), Some("win.export::txt"));
        sec.append(Some("Copy the whole translation"), Some("win.export::copy"));
        menu.append_section(None, &sec);
        let sec = gio::Menu::new();
        sec.append(Some("Translate whole document"), Some("win.translate-all"));
        sec.append(Some("Re-translate"), Some("win.retranslate"));
        menu.append_section(None, &sec);
        let sec = gio::Menu::new();
        sec.append(Some("Translate selected text anywhere (auto popup)"), Some("app.watch"));
        sec.append(Some("Preferences"), Some("app.prefs"));
        sec.append(Some("Keyboard shortcuts"), Some("win.help"));
        menu.append_section(None, &sec);
        let sec = gio::Menu::new();
        sec.append(Some("Quit DinoReads"), Some("app.quit"));
        menu.append_section(None, &sec);
        let menu_btn = gtk::MenuButton::new();
        menu_btn.set_icon_name("open-menu-symbolic");
        menu_btn.set_menu_model(Some(&menu));
        let lib_btn = icon_button("user-bookmarks-symbolic", "Library: highlights, vocabulary, history (Ctrl+L)");
        lib_btn.set_action_name(Some("app.library"));
        header.pack_end(&menu_btn);
        header.pack_end(&lib_btn);
        win.set_titlebar(Some(&header));

        // ---- toolbar: languages + view
        let mut from_names: Vec<&str> = vec!["Detect language"];
        from_names.extend(langs::LANGS.iter().map(|l| l.1));
        let from_dd = gtk::DropDown::from_strings(&from_names);
        from_dd.set_tooltip_text(Some("Translate from"));
        let to_names: Vec<&str> = langs::LANGS.iter().map(|l| l.1).collect();
        let to_dd = gtk::DropDown::from_strings(&to_names);
        to_dd.set_tooltip_text(Some("Translate to"));
        let swap = icon_button("object-flip-horizontal-symbolic", "Swap languages");
        swap.set_action_name(Some("win.swap"));
        let orig_btn = gtk::ToggleButton::with_label("Original");
        orig_btn.set_tooltip_text(Some("Show the original next to the translation"));
        orig_btn.set_active(s.show_original);
        let hover_btn = gtk::ToggleButton::with_label("Hover");
        hover_btn.set_tooltip_text(Some("Hover a paragraph to highlight its pair. With the original hidden, hovering shows it as a tooltip."));
        hover_btn.set_active(s.hover_mode);
        let smaller = gtk::Button::with_label("A−");
        smaller.set_action_name(Some("win.zoom-out"));
        smaller.set_tooltip_text(Some("Smaller text (Ctrl+−)"));
        let bigger = gtk::Button::with_label("A+");
        bigger.set_action_name(Some("win.zoom-in"));
        bigger.set_tooltip_text(Some("Larger text (Ctrl++)"));
        let live_btn = gtk::ToggleButton::with_label("Live");
        live_btn.set_tooltip_text(Some("Re-read this screen area every 1.5 s and translate changes (subtitles, chats, games)"));
        let recap_btn = icon_button("view-refresh-symbolic", "Read the screen area again (Ctrl+R)");
        recap_btn.set_action_name(Some("win.recapture"));

        let bar1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar1.add_css_class("sr-toolbar");
        bar1.append(&from_dd);
        bar1.append(&swap);
        bar1.append(&to_dd);
        bar1.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let view = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        view.add_css_class("linked");
        view.append(&orig_btn);
        view.append(&hover_btn);
        bar1.append(&view);
        let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        zoom.add_css_class("linked");
        zoom.append(&smaller);
        zoom.append(&bigger);
        bar1.append(&zoom);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        bar1.append(&spacer);
        bar1.append(&live_btn);
        bar1.append(&recap_btn);
        let split_btn = gtk::Button::with_label("Stop split screen");
        split_btn.add_css_class("destructive-action");
        split_btn.set_tooltip_text(Some("Stop following the screen"));
        split_btn.set_visible(false);
        bar1.append(&split_btn);

        // ---- toolbar: search
        let search = gtk::SearchEntry::new();
        search.set_hexpand(true);
        search.set_placeholder_text(Some("Search the translation (Ctrl+F) — the rest of the document is translated as needed"));
        let scope_dd = gtk::DropDown::from_strings(&["Translation", "Original", "Both"]);
        scope_dd.set_tooltip_text(Some("Where to search"));
        let prev = icon_button("go-up-symbolic", "Previous match (Shift+Enter)");
        let next = icon_button("go-down-symbolic", "Next match (Enter)");
        let count = gtk::Label::new(None);
        count.add_css_class("sr-count");
        let only = gtk::CheckButton::with_label("Only matches");
        only.set_tooltip_text(Some("Hide paragraphs without a match"));
        let bar2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar2.add_css_class("sr-toolbar");
        bar2.append(&search);
        bar2.append(&scope_dd);
        let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        nav.add_css_class("linked");
        nav.append(&prev);
        nav.append(&next);
        bar2.append(&nav);
        bar2.append(&count);
        bar2.append(&only);

        // ---- status
        let spinner = gtk::Spinner::new();
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.set_wrap(true);
        status.set_hexpand(true);
        status.set_max_width_chars(90);
        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        status_bar.add_css_class("sr-toast");
        status_bar.append(&spinner);
        status_bar.append(&status);
        status_bar.set_visible(false);
        status_bar.set_halign(gtk::Align::Center);
        status_bar.set_valign(gtk::Align::End);
        status_bar.set_margin_bottom(18);
        status_bar.set_margin_start(18);
        status_bar.set_margin_end(18);
        status_bar.set_can_target(false);

        // ---- list
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let match_set: Rc<RefCell<HashSet<usize>>> = Default::default();
        let filter = {
            let set = match_set.clone();
            gtk::CustomFilter::new(move |obj| {
                obj.downcast_ref::<glib::BoxedAnyObject>()
                    .map(|b| set.borrow().contains(&*b.borrow::<usize>()))
                    .unwrap_or(true)
            })
        };
        let fmodel = gtk::FilterListModel::new(Some(store.clone()), None::<gtk::Filter>);
        let selection = gtk::NoSelection::new(Some(fmodel.clone()));
        let list = gtk::ListView::new(Some(selection), None::<gtk::ListItemFactory>);
        list.set_vexpand(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&list));
        scroller.set_vexpand(true);

        let doc_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        doc_page.append(&bar1);
        doc_page.append(&bar2);
        doc_page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        // status floats over the list so it never shifts the paragraphs
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroller));
        overlay.add_overlay(&status_bar);
        doc_page.append(&overlay);

        // ---- welcome page
        let welcome_text = gtk::TextView::new();
        welcome_text.set_wrap_mode(gtk::WrapMode::WordChar);
        welcome_text.set_left_margin(8);
        welcome_text.set_right_margin(8);
        welcome_text.set_top_margin(8);
        welcome_text.set_bottom_margin(8);
        let welcome = Self::welcome_page(&welcome_text);

        let stack = gtk::Stack::new();
        stack.add_named(&welcome, Some("welcome"));
        stack.add_named(&doc_page, Some("doc"));
        stack.set_visible_child_name("welcome");
        win.set_child(Some(&stack));

        // context menu added to every paragraph label
        let label_menu = gio::Menu::new();
        let sec = gio::Menu::new();
        let hl = gio::Menu::new();
        for (c, name) in style::COLORS {
            hl.append(Some(name), Some(&format!("win.highlight::{c}")));
        }
        sec.append_submenu(Some("Highlight selection"), &hl);
        sec.append(Some("Save selection to vocabulary"), Some("win.vocab"));
        sec.append(Some("Translate selection (popup)"), Some("win.lookup"));
        label_menu.append_section(None, &sec);
        let sec = gio::Menu::new();
        sec.append(Some("Bookmark paragraph"), Some("win.bookmark"));
        sec.append(Some("Listen to paragraph"), Some("win.speak"));
        sec.append(Some("Copy paragraph translation"), Some("win.copy-para"));
        label_menu.append_section(None, &sec);

        Rc::new(Reader {
            win,
            stack,
            list,
            store,
            fmodel,
            filter,
            match_set,
            subtitle,
            status,
            status_bar,
            spinner,
            from_dd,
            to_dd,
            search,
            scope_dd,
            count,
            only,
            orig_btn,
            hover_btn,
            live_btn,
            recap_btn,
            split_btn,
            welcome_text,
            recent_menu,
            label_menu,
            show_orig: Cell::new(s.show_original),
            split_override: Cell::new(false),
            hover: Cell::new(s.hover_mode),
            syncing: Cell::new(false),
            st: RefCell::new(State::default()),
        })
    }

    /// First run (e.g. after installing the .deb): offer the global shortcuts and start-at-login.
    fn setup_banner() -> Option<gtk::Box> {
        if settings::get().setup_dismissed || !system::gnome_available() || system::shortcuts_installed() {
            return None;
        }
        let banner = gtk::Box::new(gtk::Orientation::Vertical, 8);
        banner.add_css_class("sr-banner");
        let l = gtk::Label::new(None);
        l.set_wrap(true);
        l.set_xalign(0.0);
        l.set_markup(
            "<b>Finish setting up DinoReads</b>\nAdd the keyboard shortcuts (Super+Alt+T, O, W, R, P) so it works in every app, and start it in the tray when you log in.",
        );
        banner.append(&l);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_halign(gtk::Align::End);
        let later = gtk::Button::with_label("Not now");
        let go = gtk::Button::with_label("Set up");
        go.add_css_class("suggested-action");
        row.append(&later);
        row.append(&go);
        banner.append(&row);
        {
            let banner = banner.clone();
            later.connect_clicked(move |_| {
                settings::update(|s| s.setup_dismissed = true);
                banner.set_visible(false);
            });
        }
        {
            let banner = banner.clone();
            let l = l.clone();
            let row = row.clone();
            go.connect_clicked(move |_| {
                let sc = system::install_shortcuts();
                let auto = system::set_autostart(true);
                match (sc, auto) {
                    (Ok(_), Ok(())) => {
                        l.set_markup("<b>All set.</b> Select text anywhere and press Super+Alt+T, or press Super+Alt+P for split screen.");
                        row.set_visible(false);
                        let banner = banner.clone();
                        glib::timeout_add_local_once(Duration::from_secs(8), move || banner.set_visible(false));
                    }
                    (Err(e), _) | (_, Err(e)) => l.set_text(&format!("Could not finish the setup: {e}")),
                }
            });
        }
        Some(banner)
    }

    fn welcome_page(text: &gtk::TextView) -> gtk::Widget {
        let b = gtk::Box::new(gtk::Orientation::Vertical, 14);
        b.set_valign(gtk::Align::Center);
        b.set_halign(gtk::Align::Center);
        b.set_margin_top(30);
        b.set_margin_bottom(30);
        b.set_margin_start(30);
        b.set_margin_end(30);
        b.set_size_request(620, -1);
        if let Some(banner) = Self::setup_banner() {
            b.append(&banner);
        }
        let icon = gtk::Image::from_icon_name("dinoreads");
        icon.set_pixel_size(112);
        b.append(&icon);
        let t = gtk::Label::new(Some("DinoReads"));
        t.add_css_class("sr-welcome-title");
        b.append(&t);
        let sub = gtk::Label::new(Some(
            "Read anything in another language side by side: documents, web pages, apps, images and video subtitles.",
        ));
        sub.set_wrap(true);
        sub.set_justify(gtk::Justification::Center);
        sub.add_css_class("sr-dim");
        b.append(&sub);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_homogeneous(true);
        for (label, action) in [
            ("Open file…", "win.open"),
            ("Paste text", "win.paste"),
            ("Read screen area", "app.ocr"),
            ("Library", "app.library"),
        ] {
            let btn = gtk::Button::with_label(label);
            btn.set_action_name(Some(action));
            row.append(&btn);
        }
        b.append(&row);
        let frame = gtk::Frame::new(None);
        let sc = gtk::ScrolledWindow::new();
        sc.set_min_content_height(130);
        sc.set_child(Some(text));
        frame.set_child(Some(&sc));
        b.append(&frame);
        let go = gtk::Button::with_label("Translate this text");
        go.add_css_class("suggested-action");
        go.set_halign(gtk::Align::End);
        go.set_action_name(Some("win.translate-typed"));
        b.append(&go);
        let keys = gtk::Label::new(None);
        keys.set_xalign(0.0);
        keys.add_css_class("sr-dim");
        keys.add_css_class("sr-small");
        let mut m = String::from("<b>Anywhere on your desktop</b>\n");
        for (_, name, _, key) in system::SHORTCUTS {
            m.push_str(&format!(
                "<tt>{:<14}</tt> {}\n",
                glib::markup_escape_text(&system::pretty_key(key)),
                glib::markup_escape_text(name.trim_start_matches("DinoReads: "))
            ));
        }
        m.push_str("Drop a file or text on this window to open it. Set up the shortcuts in Preferences.");
        keys.set_markup(&m);
        b.append(&keys);
        let sc = gtk::ScrolledWindow::new();
        sc.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        sc.set_child(Some(&b));
        sc.upcast()
    }

    fn setup(self: &Rc<Self>) {
        self.sync_langs();
        self.rebuild_recent();

        // ---- list factory
        let factory = gtk::SignalListItemFactory::new();
        let me = self.clone();
        factory.connect_setup(move |_, obj| {
            if let Some(li) = obj.downcast_ref::<gtk::ListItem>() {
                li.set_activatable(false);
                li.set_selectable(false);
                li.set_child(Some(&me.make_row()));
            }
        });
        let me = self.clone();
        factory.connect_bind(move |_, obj| {
            let Some(li) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(item), Some(row)) = (li.item(), li.child()) else { return };
            let Some(idx) = item.downcast_ref::<glib::BoxedAnyObject>().map(|b| *b.borrow::<usize>()) else { return };
            row.set_widget_name(&idx.to_string());
            me.st.borrow_mut().bound.insert(idx, row.clone());
            me.render_row(idx, &row);
            me.schedule_pump();
        });
        let me = self.clone();
        factory.connect_unbind(move |_, obj| {
            let Some(li) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let Some(row) = li.child() else { return };
            if let Ok(idx) = row.widget_name().parse::<usize>() {
                let mut st = me.st.borrow_mut();
                if st.bound.get(&idx) == Some(&row) {
                    st.bound.remove(&idx);
                }
            }
        });
        self.list.set_factory(Some(&factory));

        // ---- toolbar signals
        let me = self.clone();
        self.from_dd.connect_selected_notify(move |_| me.langs_changed());
        let me = self.clone();
        self.to_dd.connect_selected_notify(move |_| me.langs_changed());
        let me = self.clone();
        self.orig_btn.connect_toggled(move |b| {
            me.show_orig.set(b.is_active());
            if !me.split_override.get() {
                settings::update(|s| s.show_original = b.is_active());
            }
            me.refresh_bound();
        });
        let me = self.clone();
        self.hover_btn.connect_toggled(move |b| {
            me.hover.set(b.is_active());
            settings::update(|s| s.hover_mode = b.is_active());
            me.refresh_bound();
        });
        let me = self.clone();
        self.live_btn.connect_toggled(move |b| me.set_live(b.is_active()));
        let me = self.clone();
        self.split_btn.connect_clicked(move |_| me.stop_split());

        // ---- search
        let me = self.clone();
        self.search.connect_search_changed(move |e| {
            // Enter may already have run this exact search; don't reset the position
            if fold::fold_str(e.text().trim()) != me.st.borrow().find.q {
                me.run_find(false);
            }
        });
        let me = self.clone();
        self.search.connect_activate(move |_| me.enter_step(1));
        let me = self.clone();
        self.search.connect_next_match(move |_| me.step(1));
        let me = self.clone();
        self.search.connect_previous_match(move |_| me.step(-1));
        self.search.connect_stop_search(|e| e.set_text(""));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            if (key == gdk::Key::Return || key == gdk::Key::KP_Enter) && state.contains(gdk::ModifierType::SHIFT_MASK) {
                me.enter_step(-1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.search.add_controller(keys);
        let me = self.clone();
        self.scope_dd.connect_selected_notify(move |_| me.run_find(false));
        if let Some(nav) = self.count.prev_sibling() {
            if let Some(prev) = nav.first_child().and_then(|w| w.downcast::<gtk::Button>().ok()) {
                let me = self.clone();
                prev.connect_clicked(move |_| me.step(-1));
            }
            if let Some(next) = nav.last_child().and_then(|w| w.downcast::<gtk::Button>().ok()) {
                let me = self.clone();
                next.connect_clicked(move |_| me.step(1));
            }
        }
        let me = self.clone();
        self.only.connect_toggled(move |_| me.apply_filter());

        // ---- drag and drop
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
        drop.set_types(&[gdk::FileList::static_type(), glib::Type::STRING]);
        let me = self.clone();
        drop.connect_drop(move |_, value, _, _| {
            if let Ok(files) = value.get::<gdk::FileList>() {
                if let Some(p) = files.files().first().and_then(|f| f.path()) {
                    me.open_file(p);
                    return true;
                }
            }
            if let Ok(text) = value.get::<String>() {
                me.load_text("Dropped text", &text);
                return true;
            }
            false
        });
        self.win.add_controller(drop);

        self.install_actions();

        let me = self.clone();
        self.win.connect_close_request(move |_| {
            me.stop_split();
            me.live_btn.set_active(false);
            me.set_live(false);
            app::maybe_quit();
            glib::Propagation::Proceed
        });
    }

    fn install_actions(self: &Rc<Self>) {
        let add = |name: &str, f: Box<dyn Fn(Option<&glib::Variant>)>| {
            let a = gio::SimpleAction::new(name, None);
            a.connect_activate(move |_, p| f(p));
            self.win.add_action(&a);
        };
        let me = self.clone();
        add("open", Box::new(move |_| me.open_dialog()));
        let me = self.clone();
        add("paste", Box::new(move |_| me.paste_clipboard()));
        let me = self.clone();
        add("find", Box::new(move |_| {
            if me.stack.visible_child_name().as_deref() == Some("doc") {
                me.search.grab_focus();
            }
        }));
        let me = self.clone();
        add("swap", Box::new(move |_| me.swap_langs()));
        let me = self.clone();
        add("zoom-in", Box::new(move |_| me.zoom(1)));
        let me = self.clone();
        add("zoom-out", Box::new(move |_| me.zoom(-1)));
        let me = self.clone();
        add("retranslate", Box::new(move |_| me.reset_translations()));
        let me = self.clone();
        add("translate-all", Box::new(move |_| {
            me.st.borrow_mut().all_user = true;
            me.schedule_pump();
        }));
        let me = self.clone();
        add("recapture", Box::new(move |_| me.live_tick(true)));
        let me = self.clone();
        add("vocab", Box::new(move |_| me.vocab_selection()));
        let me = self.clone();
        add("lookup", Box::new(move |_| {
            if let Some((_, _, _, _, text)) = me.selection() {
                popup::get().show(&text, popup::Mode::Focus, None);
            }
        }));
        let me = self.clone();
        add("bookmark", Box::new(move |_| {
            if let Some(i) = me.st.borrow().current {
                let me2 = me.clone();
                glib::idle_add_local_once(move || me2.toggle_bookmark(i));
            }
        }));
        let me = self.clone();
        add("speak", Box::new(move |_| me.speak_current()));
        let me = self.clone();
        add("copy-para", Box::new(move |_| {
            let st = me.st.borrow();
            if let Some(t) = st.current.and_then(|i| st.paras.get(i)).and_then(|p| p.trans.clone()) {
                me.win.clipboard().set_text(&t);
            }
        }));
        let me = self.clone();
        add("translate-typed", Box::new(move |_| {
            let b = me.welcome_text.buffer();
            let (s, e) = b.bounds();
            let text = b.text(&s, &e, false).to_string();
            if !text.trim().is_empty() {
                me.load_text("Text", &text);
            }
        }));
        let me = self.clone();
        add("help", Box::new(move |_| me.show_help()));

        let hl = gio::SimpleAction::new("highlight", Some(glib::VariantTy::STRING));
        let me = self.clone();
        hl.connect_activate(move |_, p| {
            let color = p.and_then(|v| v.str()).unwrap_or("yellow").to_string();
            me.highlight_selection(&color);
        });
        self.win.add_action(&hl);

        let ex = gio::SimpleAction::new("export", Some(glib::VariantTy::STRING));
        let me = self.clone();
        ex.connect_activate(move |_, p| {
            let kind = match p.and_then(|v| v.str()) {
                Some("txt") => Export::Text,
                Some("copy") => Export::Copy,
                _ => Export::Markdown,
            };
            me.request_export(kind);
        });
        self.win.add_action(&ex);

        let rec = gio::SimpleAction::new("open-recent", Some(glib::VariantTy::STRING));
        let me = self.clone();
        rec.connect_activate(move |_, p| {
            if let Some(path) = p.and_then(|v| v.str()) {
                me.open_file(PathBuf::from(path));
            }
        });
        self.win.add_action(&rec);

        if let Some(app) = app::application() {
            for (a, k) in [
                ("win.open", vec!["<Control>o"]),
                ("win.paste", vec!["<Control><Shift>v"]),
                ("win.find", vec!["<Control>f"]),
                ("win.zoom-in", vec!["<Control>plus", "<Control>equal", "<Control>KP_Add"]),
                ("win.zoom-out", vec!["<Control>minus", "<Control>KP_Subtract"]),
                ("win.retranslate", vec!["F5"]),
                ("win.recapture", vec!["<Control>r"]),
                ("win.highlight::yellow", vec!["<Control>h"]),
                ("win.vocab", vec!["<Control>d"]),
                ("win.bookmark", vec!["<Control>b"]),
                ("win.export::md", vec!["<Control>e"]),
                ("win.help", vec!["<Control>question", "F1"]),
                ("app.library", vec!["<Control>l"]),
                ("app.quit", vec!["<Control>q"]),
            ] {
                app.set_accels_for_action(a, &k);
            }
        }
    }

    fn make_row(self: &Rc<Self>) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("sr-row");
        let pair = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pair.set_homogeneous(true);
        pair.set_hexpand(true);
        pair.add_css_class("sr-pair");
        let o = para_label("sr-orig");
        let t = para_label("sr-trans");
        o.set_extra_menu(Some(&self.label_menu));
        t.set_extra_menu(Some(&self.label_menu));
        pair.append(&o);
        pair.append(&t);
        let star = gtk::Button::from_icon_name("non-starred-symbolic");
        star.add_css_class("flat");
        star.set_valign(gtk::Align::Start);
        star.set_tooltip_text(Some("Bookmark this paragraph (Ctrl+B)"));
        row.append(&pair);
        row.append(&star);

        let me = self.clone();
        star.connect_clicked(move |b| {
            if let Some(i) = row_index(b.upcast_ref()) {
                me.toggle_bookmark(i);
            }
        });
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        click.connect_pressed(move |g, _, _, _| {
            if let Some(i) = g.widget().and_then(|w| row_index(&w)) {
                me.tap(i);
            }
        });
        row.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        let me = self.clone();
        motion.connect_enter(move |c, _, _| {
            if me.hover.get() {
                if let Some(w) = c.widget() {
                    w.add_css_class("sr-hover");
                    // split screen: outline the original on the screen
                    if let Some(r) = row_index(&w).and_then(|i| me.split_rect(i)) {
                        crate::split::show_frame(r, None);
                    }
                }
            }
        });
        let me = self.clone();
        motion.connect_leave(move |c| {
            if let Some(w) = c.widget() {
                w.remove_css_class("sr-hover");
            }
            if me.st.borrow().split.is_some() {
                crate::split::hide_frame(150);
            }
        });
        row.add_controller(motion);
        row
    }

    fn spans<'a>(st: &'a State, idx: usize, side: Side, text: &str) -> Vec<(usize, usize, &'static str)> {
        let mut v = Vec::new();
        for h in st.highlights.iter().filter(|h| h.para == idx && h.side == side.key()) {
            let r = if text.get(h.start..h.end) == Some(h.text.as_str()) {
                Some((h.start, h.end))
            } else {
                text.find(&h.text).map(|p| (p, p + h.text.len()))
            };
            if let Some((s, e)) = r {
                v.push((s, e, color_static(&h.color)));
            }
        }
        let m = &st.find.matches;
        let start = m.partition_point(|x| x.para < idx);
        for (k, x) in m.iter().enumerate().skip(start) {
            if x.para != idx {
                break;
            }
            if x.side == side {
                v.push((x.s, x.e, if st.find.cur == Some(k) { "current" } else { "match" }));
            }
        }
        v
    }

    fn render_row(&self, idx: usize, row: &gtk::Widget) {
        let Some((pair, o, t, star)) = row_parts(row) else { return };
        let st = self.st.borrow();
        let Some(p) = st.paras.get(idx) else { return };
        let show_orig = self.show_orig.get();
        o.set_visible(show_orig);
        if show_orig {
            pair.add_css_class("sr-two");
        } else {
            pair.remove_css_class("sr-two");
        }
        if o.text() != p.orig {
            o.set_text(&p.orig);
        }
        o.set_attributes(Some(&style::attrs(&Self::spans(&st, idx, Side::Orig, &p.orig))));
        t.remove_css_class("sr-pending");
        t.remove_css_class("sr-error");
        t.set_tooltip_text(None);
        match (&p.trans, &p.err) {
            (Some(tr), _) => {
                if t.text() != *tr {
                    t.set_text(tr);
                }
                t.set_attributes(Some(&style::attrs(&Self::spans(&st, idx, Side::Trans, tr))));
                if self.hover.get() && !show_orig {
                    let tip: String = p.orig.chars().take(900).collect();
                    t.set_tooltip_text(Some(&tip));
                }
            }
            (None, Some(e)) => {
                t.set_text("⚠ Translation failed — click to retry");
                t.set_tooltip_text(Some(e));
                t.add_css_class("sr-error");
                t.set_attributes(None);
            }
            (None, None) => {
                // the original as a placeholder keeps the row height stable
                t.set_text(&p.orig);
                t.add_css_class("sr-pending");
                t.set_attributes(None);
            }
        }
        if self.hover.get() && show_orig && p.trans.is_some() {
            let tip: String = p.trans.as_deref().unwrap_or("").chars().take(900).collect();
            o.set_tooltip_text(Some(&tip));
        } else {
            o.set_tooltip_text(None);
        }
        if st.current == Some(idx) {
            row.add_css_class("sr-current");
        } else {
            row.remove_css_class("sr-current");
        }
        let marked = st.highlights.iter().any(|h| h.para == idx && h.side == "para");
        if marked {
            row.add_css_class("sr-bookmarked");
            star.set_icon_name("starred-symbolic");
        } else {
            row.remove_css_class("sr-bookmarked");
            star.set_icon_name("non-starred-symbolic");
        }
    }

    fn render(&self, idx: usize) {
        let row = self.st.borrow().bound.get(&idx).cloned();
        if let Some(row) = row {
            self.render_row(idx, &row);
        }
    }

    fn refresh_bound(&self) {
        let rows: Vec<(usize, gtk::Widget)> = self.st.borrow().bound.iter().map(|(i, w)| (*i, w.clone())).collect();
        for (i, w) in rows {
            self.render_row(i, &w);
        }
    }

    fn tap(self: &Rc<Self>, idx: usize) {
        let (old, retry) = {
            let mut st = self.st.borrow_mut();
            let old = st.current.replace(idx);
            let retry = st.paras.get(idx).is_some_and(|p| p.err.is_some());
            if retry {
                st.paras[idx].err = None;
            }
            (old, retry)
        };
        if let Some(o) = old.filter(|&o| o != idx) {
            self.render(o);
        }
        self.render(idx);
        if retry {
            self.schedule_pump();
        }
        if let Some(r) = self.split_rect(idx) {
            crate::split::show_frame(r, Some(1500));
        }
    }

    /// Screen rectangle of a paragraph while split screen is on.
    fn split_rect(&self, idx: usize) -> Option<(i32, i32, i32, i32)> {
        let st = self.st.borrow();
        st.split.as_ref()?;
        st.paras.get(idx)?.rect
    }

    // ------------------------------------------------------------ loading

    pub fn present(&self) {
        self.win.present();
    }

    pub fn load_text(self: &Rc<Self>, title: &str, text: &str) {
        let doc = doc::from_text(title, text);
        if doc.paras.is_empty() {
            self.present();
            self.flash("There is no text to translate.");
            return;
        }
        self.load_doc(doc, true);
    }

    pub fn paste_clipboard(self: &Rc<Self>) {
        let me = self.clone();
        let clip = self.win.clipboard();
        glib::spawn_future_local(async move {
            match clip.read_text_future().await {
                Ok(Some(t)) if !t.trim().is_empty() => me.load_text("Clipboard", &t),
                _ => {
                    me.present();
                    me.flash("The clipboard has no text.");
                }
            }
        });
    }

    pub fn open_dialog(self: &Rc<Self>) {
        let d = gtk::FileChooserNative::new(
            Some("Open a document"),
            Some(&self.win),
            gtk::FileChooserAction::Open,
            Some("_Open"),
            Some("_Cancel"),
        );
        let docs = gtk::FileFilter::new();
        docs.set_name(Some("Documents and images"));
        for p in ["*.pdf", "*.txt", "*.md", "*.docx", "*.odt", "*.html", "*.htm", "*.srt", "*.vtt", "*.png", "*.jpg", "*.jpeg", "*.webp", "*.tif", "*.tiff", "*.bmp"] {
            docs.add_pattern(p);
            docs.add_pattern(&p.to_uppercase());
        }
        let all = gtk::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        d.add_filter(&docs);
        d.add_filter(&all);
        let me = self.clone();
        d.connect_response(move |d, r| {
            if r == gtk::ResponseType::Accept {
                if let Some(p) = d.file().and_then(|f| f.path()) {
                    me.open_file(p);
                }
            }
            DIALOG.with(|c| c.borrow_mut().take());
        });
        d.show();
        DIALOG.with(|c| *c.borrow_mut() = Some(d));
    }

    pub fn open_file(self: &Rc<Self>, path: PathBuf) {
        self.present();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.set_busy(Some(format!("Opening {name}…")));
        let (tx, rx) = async_channel::unbounded::<(usize, usize)>();
        let me = self.clone();
        glib::spawn_future_local(async move {
            while let Ok((d, t)) = rx.recv().await {
                if t > 0 && d < t {
                    me.set_busy(Some(format!("Scanned PDF: reading page {} of {t} with OCR…", d + 1)));
                }
            }
        });
        let me = self.clone();
        let p2 = path.clone();
        worker::run(
            move || doc::load_file(&p2, &|d, t| {
                let _ = tx.send_blocking((d, t));
            }),
            move |res| {
                me.set_busy(None);
                match res {
                    Ok(doc) => {
                        if let Source::File(p) = &doc.source {
                            settings::push_recent(&p.to_string_lossy());
                        }
                        me.rebuild_recent();
                        me.load_doc(doc, true);
                    }
                    Err(e) => me.error(&format!("Cannot open {name}: {e}")),
                }
            },
        );
    }

    pub fn ocr_started(&self) {
        self.present();
        self.set_busy(Some("Reading text from the screen…".into()));
    }

    pub fn load_doc(self: &Rc<Self>, doc: Doc, fresh: bool) {
        let n = doc.paras.len();
        let is_region = matches!(doc.source, Source::Region(_)) && x11::full_access();
        let title = doc.title.clone();
        let leaves_split = fresh
            && self.st.borrow().split.as_ref().is_some_and(|s| !matches!(doc.source, Source::Region(r) if r == s.orig));
        if leaves_split {
            self.stop_split();
        }
        {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
            st.inflight = 0;
            st.paras = doc.paras.iter().enumerate().map(|(i, t)| P::new(t, doc.rects.get(i).copied().flatten())).collect();
            st.highlights = store::highlights_for(&doc.key);
            st.current = None;
            st.find.matches.clear();
            st.find.cur = None;
            if fresh {
                st.all_user = false;
                st.all_search = false;
                st.export = None;
                st.detected.clear();
            }
            st.doc = Some(doc);
        }
        if fresh {
            self.set_busy(None);
            if !is_region && self.live_btn.is_active() {
                self.live_btn.set_active(false);
            }
        }
        self.live_btn.set_visible(is_region);
        self.recap_btn.set_visible(is_region);
        self.win.set_title(Some(&format!("{title} — DinoReads")));
        self.update_subtitle();
        self.stack.set_visible_child_name("doc");
        let objs: Vec<glib::BoxedAnyObject> = (0..n).map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objs);
        if !self.search.text().is_empty() {
            self.run_find(!fresh);
        } else {
            self.apply_filter();
        }
        let jump = self.st.borrow_mut().jump.take();
        if let Some(j) = jump.filter(|&j| j < n) {
            let me = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(120), move || {
                me.st.borrow_mut().current = Some(j);
                me.scroll_to(j);
                me.refresh_bound();
            });
        } else if fresh {
            self.scroll_to(0);
        }
        self.schedule_pump();
        self.refresh_status();
        if fresh {
            self.present();
        }
    }

    /// Open a document and scroll to a paragraph (from the Library).
    pub fn open_at(self: &Rc<Self>, path: &str, para: usize) {
        let same = self.st.borrow().doc.as_ref().is_some_and(|d| matches!(&d.source, Source::File(p) if p.to_string_lossy() == path));
        if same {
            self.present();
            self.st.borrow_mut().current = Some(para);
            self.scroll_to(para);
            self.refresh_bound();
            return;
        }
        self.st.borrow_mut().jump = Some(para);
        self.open_file(PathBuf::from(path));
    }

    fn update_subtitle(&self) {
        let st = self.st.borrow();
        let Some(doc) = &st.doc else { return };
        let s = settings::get();
        let from = if s.source_lang == "auto" {
            if st.detected.is_empty() { "Auto".to_string() } else { langs::name(&st.detected) }
        } else {
            langs::name(&s.source_lang)
        };
        self.subtitle.set_text(&format!("{} · {} paragraphs · {} → {}", doc.title, st.paras.len(), from, langs::name(&s.target_lang)));
    }

    fn rebuild_recent(&self) {
        self.recent_menu.remove_all();
        for p in settings::get().recent.iter().take(12) {
            let name = std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
            let item = gio::MenuItem::new(Some(&name), None);
            item.set_action_and_target_value(Some("win.open-recent"), Some(&p.to_variant()));
            self.recent_menu.append_item(&item);
        }
        if self.recent_menu.n_items() == 0 {
            self.recent_menu.append(Some("No recent files"), Some("win.none"));
        }
    }

    // ------------------------------------------------------------ translation pump

    fn all_wanted(st: &State) -> bool {
        st.all_search || st.all_user || st.export.is_some()
    }

    fn schedule_pump(self: &Rc<Self>) {
        {
            let mut st = self.st.borrow_mut();
            if st.pump_scheduled {
                return;
            }
            st.pump_scheduled = true;
        }
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(40), move || {
            me.st.borrow_mut().pump_scheduled = false;
            me.pump();
        });
    }

    fn pump(self: &Rc<Self>) {
        loop {
            let job = {
                let mut st = self.st.borrow_mut();
                if st.inflight >= 2 || st.paras.is_empty() {
                    None
                } else {
                    let n = st.paras.len();
                    let mut order: Vec<usize> = st.bound.keys().copied().filter(|&i| i < n && st.paras[i].needs()).collect();
                    order.sort_unstable();
                    if Self::all_wanted(&st) {
                        let bound: HashSet<usize> = order.iter().copied().collect();
                        order.extend((0..n).filter(|i| !bound.contains(i) && st.paras[*i].needs()));
                    }
                    if order.is_empty() {
                        None
                    } else {
                        let mut idxs = Vec::new();
                        let mut size = 0usize;
                        for i in order {
                            let l = st.paras[i].orig.len();
                            if !idxs.is_empty() && (size + l > 3500 || idxs.len() >= 30) {
                                break;
                            }
                            idxs.push(i);
                            size += l;
                        }
                        for &i in &idxs {
                            st.paras[i].pending = true;
                        }
                        st.inflight += 1;
                        let texts: Vec<String> = idxs.iter().map(|&i| st.paras[i].orig.clone()).collect();
                        Some((idxs, texts, st.gen))
                    }
                }
            };
            let Some((idxs, texts, gen)) = job else { break };
            let opts = translate::Opts::current();
            let me = self.clone();
            worker::run(
                move || translate::translate_many(&texts, &opts),
                move |(res, det)| me.on_batch(gen, idxs, res, det),
            );
        }
        self.refresh_status();
    }

    fn on_batch(self: &Rc<Self>, gen: u64, idxs: Vec<usize>, res: Vec<Result<String, String>>, det: String) {
        let mut failed = 0;
        let mut last_err = String::new();
        {
            let mut st = self.st.borrow_mut();
            if st.gen != gen {
                return;
            }
            st.inflight = st.inflight.saturating_sub(1);
            for (&i, r) in idxs.iter().zip(res) {
                let Some(p) = st.paras.get_mut(i) else { continue };
                p.pending = false;
                match r {
                    Ok(t) => {
                        p.trans_f = Some(fold::fold(&t));
                        p.trans = Some(t);
                        p.err = None;
                    }
                    Err(e) => {
                        failed += 1;
                        last_err = e.clone();
                        p.err = Some(e);
                    }
                }
            }
            if !det.is_empty() && st.detected.is_empty() {
                st.detected = det;
            }
            if failed > 0 {
                st.last_error = last_err.clone();
            }
        }
        self.update_subtitle();
        for &i in &idxs {
            self.render(i);
        }
        if failed == idxs.len() && failed > 0 {
            self.flash(&format!("Translation failed ({last_err}). Click a paragraph to retry."));
        }
        if !self.st.borrow().find.q.is_empty() {
            self.schedule_find();
        }
        self.check_export();
        self.pump();
    }

    fn progress(st: &State) -> (usize, usize) {
        (st.paras.iter().filter(|p| p.settled()).count(), st.paras.len())
    }

    fn refresh_status(&self) {
        let st = self.st.borrow();
        let (done, total) = Self::progress(&st);
        let working = st.inflight > 0;
        let msg = if let Some(b) = &st.busy {
            Some(b.clone())
        } else if st.export.is_some() && done < total {
            Some(format!("Translating the whole document for export… {done}/{total}"))
        } else if st.all_search && !st.find.q.is_empty() && done < total {
            Some(format!(
                "Translating the whole document so it can be searched… {done}/{total} · {} match{} so far",
                st.find.matches.len(),
                if st.find.matches.len() == 1 { "" } else { "es" }
            ))
        } else if st.all_user && done < total {
            Some(format!("Translating the whole document… {done}/{total}"))
        } else {
            st.flash.as_ref().map(|f| f.0.clone())
        };
        let spin = st.busy.is_some() || (working && msg.is_some());
        drop(st);
        match msg {
            Some(m) => {
                self.status.set_text(&m);
                self.status_bar.set_visible(true);
            }
            None => self.status_bar.set_visible(false),
        }
        if spin {
            self.spinner.start();
        } else {
            self.spinner.stop();
        }
    }

    fn set_busy(&self, msg: Option<String>) {
        self.st.borrow_mut().busy = msg;
        self.refresh_status();
    }

    pub fn flash(&self, msg: &str) {
        let old = self.st.borrow_mut().flash.take();
        if let Some((_, id)) = old {
            id.remove();
        }
        let id = {
            let weak = self.win.downgrade();
            glib::timeout_add_local_once(Duration::from_secs(5), move || {
                if weak.upgrade().is_some() {
                    if let Some(r) = existing() {
                        r.st.borrow_mut().flash = None;
                        r.refresh_status();
                    }
                }
            })
        };
        self.st.borrow_mut().flash = Some((msg.to_string(), id));
        self.refresh_status();
    }

    pub fn error(&self, msg: &str) {
        self.set_busy(None);
        self.present();
        if self.stack.visible_child_name().as_deref() != Some("doc") {
            // keep the user on the welcome page, but tell them
            let d = compat::AlertDialogCompat::new(&self.win, msg);
            d.show();
        } else {
            self.flash(msg);
        }
    }

    // ------------------------------------------------------------ languages

    fn sync_langs(&self) {
        let s = settings::get();
        self.syncing.set(true);
        let from = if s.source_lang == "auto" { 0 } else { langs::index_of(&s.source_lang).map(|i| i + 1).unwrap_or(0) };
        self.from_dd.set_selected(from as u32);
        if let Some(i) = langs::index_of(&s.target_lang) {
            self.to_dd.set_selected(i as u32);
        }
        self.syncing.set(false);
    }

    fn langs_changed(self: &Rc<Self>) {
        if self.syncing.get() {
            return;
        }
        let from = match self.from_dd.selected() {
            0 => "auto".to_string(),
            i => langs::LANGS.get(i as usize - 1).map(|l| l.0.to_string()).unwrap_or_else(|| "auto".into()),
        };
        let to = langs::LANGS.get(self.to_dd.selected() as usize).map(|l| l.0.to_string()).unwrap_or_else(|| "en".into());
        let s = settings::get();
        if s.source_lang == from && s.target_lang == to {
            return;
        }
        settings::update(|s| {
            s.source_lang = from;
            s.target_lang = to;
        });
        self.reset_translations();
    }

    fn swap_langs(self: &Rc<Self>) {
        let s = settings::get();
        let detected = self.st.borrow().detected.clone();
        let from = if s.source_lang == "auto" { detected } else { s.source_lang.clone() };
        if from.is_empty() || from == s.target_lang {
            self.flash("Pick the source language first (the original language isn't known yet).");
            return;
        }
        settings::update(|x| {
            x.source_lang = s.target_lang.clone();
            x.target_lang = from.clone();
        });
        self.sync_langs();
        self.reset_translations();
    }

    /// Settings changed elsewhere (preferences, popup): re-sync controls.
    pub fn apply_settings(self: &Rc<Self>) {
        let s = settings::get();
        let langs_differ = {
            let from = if self.from_dd.selected() == 0 { "auto".to_string() } else { langs::LANGS.get(self.from_dd.selected() as usize - 1).map(|l| l.0.to_string()).unwrap_or_default() };
            let to = langs::LANGS.get(self.to_dd.selected() as usize).map(|l| l.0.to_string()).unwrap_or_default();
            from != s.source_lang || to != s.target_lang
        };
        self.sync_langs();
        self.syncing.set(true);
        if !self.split_override.get() {
            self.orig_btn.set_active(s.show_original);
            self.show_orig.set(s.show_original);
        }
        self.hover_btn.set_active(s.hover_mode);
        self.syncing.set(false);
        self.hover.set(s.hover_mode);
        if langs_differ {
            self.reset_translations();
        } else {
            self.refresh_bound();
        }
    }

    pub fn reset_translations(self: &Rc<Self>) {
        {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
            st.inflight = 0;
            st.detected.clear();
            for p in st.paras.iter_mut() {
                p.trans = None;
                p.trans_f = None;
                p.pending = false;
                p.err = None;
            }
        }
        self.update_subtitle();
        if !self.search.text().is_empty() {
            self.run_find(true);
        }
        self.refresh_bound();
        self.schedule_pump();
    }

    fn zoom(&self, d: i32) {
        settings::update(|s| s.font_size = (s.font_size as i32 + d).clamp(9, 40) as u32);
        style::apply_settings();
    }

    // ------------------------------------------------------------ search

    fn schedule_find(self: &Rc<Self>) {
        let mut st = self.st.borrow_mut();
        if st.find_timer.is_some() {
            return;
        }
        let me = self.clone();
        st.find_timer = Some(glib::timeout_add_local_once(Duration::from_millis(250), move || {
            me.st.borrow_mut().find_timer = None;
            me.run_find(true);
        }));
    }

    fn run_find(self: &Rc<Self>, keep: bool) {
        let q = fold::fold_str(self.search.text().trim());
        let scope = self.scope_dd.selected();
        let need_all;
        {
            let mut st = self.st.borrow_mut();
            let prev = st.find.cur.and_then(|c| st.find.matches.get(c).copied());
            let mut matches = Vec::new();
            if !q.is_empty() {
                for (i, p) in st.paras.iter().enumerate() {
                    if scope != 0 {
                        for (s, e) in p.orig_f.find_all(&q) {
                            matches.push(M { para: i, side: Side::Orig, s, e });
                        }
                    }
                    if scope != 1 {
                        if let Some(f) = &p.trans_f {
                            for (s, e) in f.find_all(&q) {
                                matches.push(M { para: i, side: Side::Trans, s, e });
                            }
                        }
                    }
                }
            }
            let cur = if matches.is_empty() {
                None
            } else if keep {
                match prev {
                    Some(p) => Some(
                        matches
                            .iter()
                            .position(|m| (m.para, m.side, m.s) >= (p.para, p.side, p.s))
                            .unwrap_or(0),
                    ),
                    None => Some(0),
                }
            } else {
                let top = st.bound.keys().min().copied().unwrap_or(0);
                Some(matches.iter().position(|m| m.para >= top).unwrap_or(0))
            };
            let mut paras: Vec<usize> = matches.iter().map(|m| m.para).collect();
            paras.dedup();
            need_all = !q.is_empty() && scope != 1 && st.paras.iter().any(|p| p.trans.is_none() && p.err.is_none());
            st.all_search = !q.is_empty() && scope != 1;
            st.find = Find { q: q.clone(), matches, cur, paras };
        }
        self.apply_filter();
        self.refresh_bound();
        self.update_count();
        if need_all {
            self.schedule_pump();
        }
        self.refresh_status();
        if !keep && !q.is_empty() {
            self.highlight_current();
        }
    }

    fn apply_filter(&self) {
        let only = self.only.is_active() && !self.st.borrow().find.q.is_empty();
        {
            let st = self.st.borrow();
            let mut set = self.match_set.borrow_mut();
            set.clear();
            set.extend(st.find.paras.iter().copied());
        }
        if only {
            if self.fmodel.filter().is_none() {
                self.fmodel.set_filter(Some(&self.filter));
            } else {
                self.filter.changed(gtk::FilterChange::Different);
            }
        } else if self.fmodel.filter().is_some() {
            self.fmodel.set_filter(None::<&gtk::Filter>);
        }
    }

    fn update_count(&self) {
        let st = self.st.borrow();
        let t = if st.find.q.is_empty() {
            String::new()
        } else if st.find.matches.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", st.find.cur.map(|c| c + 1).unwrap_or(0), st.find.matches.len())
        };
        self.count.set_text(&t);
    }

    /// Enter in the search box: search right away if the text changed, else go to the next match.
    fn enter_step(self: &Rc<Self>, dir: i32) {
        let typed = fold::fold_str(self.search.text().trim());
        if typed != self.st.borrow().find.q {
            self.run_find(false);
        } else {
            self.step(dir);
        }
    }

    fn step(self: &Rc<Self>, dir: i32) {
        {
            let mut st = self.st.borrow_mut();
            let n = st.find.matches.len() as i32;
            if n == 0 {
                return;
            }
            let c = st.find.cur.map(|c| c as i32).unwrap_or(-1);
            st.find.cur = Some((c + dir).rem_euclid(n) as usize);
        }
        self.highlight_current();
    }

    fn highlight_current(self: &Rc<Self>) {
        let para = {
            let mut st = self.st.borrow_mut();
            let Some(m) = st.find.cur.and_then(|c| st.find.matches.get(c).copied()) else { return };
            st.current = Some(m.para);
            m.para
        };
        self.update_count();
        self.refresh_bound();
        self.scroll_to(para);
    }

    fn scroll_to(&self, idx: usize) {
        let pos = if self.fmodel.filter().is_some() {
            let st = self.st.borrow();
            st.find.paras.partition_point(|&p| p < idx)
        } else {
            idx
        };
        if (pos as u32) < self.fmodel.n_items() {
            let _ = self.list.activate_action("list.scroll-to-item", Some(&(pos as u32).to_variant()));
        }
    }

    // ------------------------------------------------------------ highlights & vocabulary

    /// The text selected in a paragraph label: (para, side, start byte, end byte, text).
    fn selection(&self) -> Option<(usize, Side, usize, usize, String)> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.win);
        let st = self.st.borrow();
        let mut found: Vec<(bool, usize, Side, usize, usize, String)> = Vec::new();
        for (&idx, row) in st.bound.iter() {
            let Some((_, o, t, _)) = row_parts(row) else { continue };
            for (lbl, side) in [(o, Side::Orig), (t, Side::Trans)] {
                let Some((a, b)) = lbl.selection_bounds() else { continue };
                if a == b {
                    continue;
                }
                let text = lbl.text().to_string();
                let (a, b) = (a.min(b), a.max(b));
                let (s, e) = (char_to_byte(&text, a), char_to_byte(&text, b));
                let sub = text[s..e].to_string();
                // the translation column shows the original until translated
                let side = if side == Side::Trans && st.paras.get(idx).is_some_and(|p| p.trans.is_none()) { Side::Orig } else { side };
                let is_focus = focus.as_ref() == Some(lbl.upcast_ref::<gtk::Widget>());
                found.push((is_focus, idx, side, s, e, sub));
            }
        }
        found.sort_by_key(|f| !f.0);
        found.into_iter().next().map(|f| (f.1, f.2, f.3, f.4, f.5)).filter(|f| !f.4.trim().is_empty())
    }

    fn doc_meta(&self) -> Option<(String, String, String)> {
        let st = self.st.borrow();
        let d = st.doc.as_ref()?;
        let path = match &d.source {
            Source::File(p) => p.to_string_lossy().into_owned(),
            _ => String::new(),
        };
        Some((d.key.clone(), d.title.clone(), path))
    }

    fn highlight_selection(self: &Rc<Self>, color: &str) {
        let Some((key, title, path)) = self.doc_meta() else { return };
        if let Some((para, side, s, e, text)) = self.selection() {
            let translation = {
                let st = self.st.borrow();
                let p = &st.paras[para];
                if side == Side::Orig { p.trans.clone().unwrap_or_default() } else { p.orig.clone() }
            };
            store::add_highlight(Highlight {
                doc_key: key,
                doc_title: title,
                doc_path: path,
                para,
                side: side.key().into(),
                start: s,
                end: e,
                text,
                translation,
                color: color.into(),
                ..Default::default()
            });
            self.flash("Highlighted. Find it again in the Library (Ctrl+L).");
        } else if let Some(i) = self.st.borrow().current {
            let me = self.clone();
            let c = color.to_string();
            glib::idle_add_local_once(move || me.bookmark(i, &c));
        } else {
            self.flash("Select some text in a paragraph first.");
        }
    }

    fn bookmark(self: &Rc<Self>, idx: usize, color: &str) {
        let Some((key, title, path)) = self.doc_meta() else { return };
        let (orig, trans) = {
            let st = self.st.borrow();
            let Some(p) = st.paras.get(idx) else { return };
            (p.orig.clone(), p.trans.clone().unwrap_or_default())
        };
        store::add_highlight(Highlight {
            doc_key: key,
            doc_title: title,
            doc_path: path,
            para: idx,
            side: "para".into(),
            start: 0,
            end: orig.len(),
            text: orig,
            translation: trans,
            color: color.into(),
            ..Default::default()
        });
    }

    fn toggle_bookmark(self: &Rc<Self>, idx: usize) {
        let existing: Vec<u64> = self.st.borrow().highlights.iter().filter(|h| h.para == idx && h.side == "para").map(|h| h.id).collect();
        if existing.is_empty() {
            self.bookmark(idx, "yellow");
            self.flash("Paragraph bookmarked.");
        } else {
            for id in existing {
                store::remove_highlight(id);
            }
        }
    }

    /// Called when the store changes.
    pub fn reload_highlights(&self) {
        let key = self.st.borrow().doc.as_ref().map(|d| d.key.clone());
        if let Some(key) = key {
            self.st.borrow_mut().highlights = store::highlights_for(&key);
            self.refresh_bound();
        }
    }

    fn vocab_selection(self: &Rc<Self>) {
        let Some((para, side, _, _, text)) = self.selection() else {
            self.flash("Select a word or phrase first.");
            return;
        };
        let context = self.st.borrow().paras.get(para).map(|p| p.orig.clone()).unwrap_or_default();
        let mut opts = translate::Opts::current();
        if side == Side::Trans {
            // a word picked in the translation: look it up in the document's language
            let source = if opts.from != "auto" { opts.from.clone() } else { self.st.borrow().detected.clone() };
            if source.is_empty() {
                self.flash("Select the word in the original column (the document language isn't known yet).");
                return;
            }
            opts.from = std::mem::replace(&mut opts.to, source);
        }
        let me = self.clone();
        let word = text.trim().to_string();
        worker::run(
            {
                let word = word.clone();
                let opts = opts.clone();
                move || translate::translate(&word, &opts)
            },
            move |r| match r {
                Ok(t) => {
                    let det = if t.detected.is_empty() { opts.from.clone() } else { t.detected.clone() };
                    let added = store::add_vocab(store::Vocab {
                        word: word.clone(),
                        translation: t.text.clone(),
                        from: det,
                        to: opts.to.clone(),
                        context,
                        ..Default::default()
                    });
                    me.flash(&if added {
                        format!("Saved “{}” → “{}” to your vocabulary.", word, t.text)
                    } else {
                        format!("“{word}” is already in your vocabulary.")
                    });
                }
                Err(e) => me.flash(&format!("Could not translate “{word}”: {e}")),
            },
        );
    }

    fn speak_current(&self) {
        let st = self.st.borrow();
        let Some(p) = st.current.and_then(|i| st.paras.get(i)) else { return };
        let s = settings::get();
        let lang = if s.source_lang != "auto" { s.source_lang.clone() } else if !st.detected.is_empty() { st.detected.clone() } else { "en".into() };
        system::speak(&p.orig, &lang);
    }

    // ------------------------------------------------------------ export

    fn request_export(self: &Rc<Self>, kind: Export) {
        if self.st.borrow().paras.is_empty() {
            self.flash("Open a document first.");
            return;
        }
        self.st.borrow_mut().export = Some(kind);
        self.schedule_pump();
        self.check_export();
    }

    fn check_export(self: &Rc<Self>) {
        let kind = {
            let mut st = self.st.borrow_mut();
            let Some(kind) = st.export else { return };
            if !st.paras.iter().all(|p| p.settled()) {
                return;
            }
            st.export = None;
            kind
        };
        self.refresh_status();
        let (title, md, txt) = {
            let st = self.st.borrow();
            let s = settings::get();
            let title = st.doc.as_ref().map(|d| d.title.clone()).unwrap_or_else(|| "document".into());
            let from = if s.source_lang == "auto" { langs::name(&st.detected) } else { langs::name(&s.source_lang) };
            let mut md = format!("# {}\n\n*{} → {} · exported by DinoReads*\n\n", title, from, langs::name(&s.target_lang));
            let mut txt = String::new();
            for p in &st.paras {
                let tr = p.trans.clone().unwrap_or_else(|| format!("[not translated: {}]", p.err.clone().unwrap_or_default()));
                md.push_str(&format!("> {}\n\n{}\n\n", p.orig.replace('\n', "\n> "), tr));
                txt.push_str(&tr);
                txt.push_str("\n\n");
            }
            (title, md, txt)
        };
        match kind {
            Export::Copy => {
                self.win.clipboard().set_text(txt.trim_end());
                self.flash("The whole translation is in the clipboard.");
            }
            Export::Markdown | Export::Text => {
                let ext = if kind == Export::Markdown { "md" } else { "txt" };
                let lang = settings::get().target_lang;
                let stem = std::path::Path::new(&title).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(title.clone());
                let d = gtk::FileChooserNative::new(Some("Export"), Some(&self.win), gtk::FileChooserAction::Save, Some("_Save"), Some("_Cancel"));
                d.set_current_name(&format!("{stem}.{lang}.{ext}"));
                let body = if kind == Export::Markdown { md } else { txt };
                let me = self.clone();
                d.connect_response(move |d, r| {
                    if r == gtk::ResponseType::Accept {
                        if let Some(p) = d.file().and_then(|f| f.path()) {
                            match std::fs::write(&p, body.as_bytes()) {
                                Ok(_) => me.flash(&format!("Saved {}", p.display())),
                                Err(e) => me.flash(&format!("Cannot save: {e}")),
                            }
                        }
                    }
                    DIALOG.with(|c| c.borrow_mut().take());
                });
                d.show();
                DIALOG.with(|c| *c.borrow_mut() = Some(d));
            }
        }
    }

    // ------------------------------------------------------------ live screen area

    fn set_live(self: &Rc<Self>, on: bool) {
        if let Some(id) = self.st.borrow_mut().live.take() {
            id.remove();
        }
        if on {
            let split = self.st.borrow().split.is_some();
            let me = self.clone();
            let id = glib::timeout_add_local(Duration::from_millis(if split { 700 } else { 1000 }), move || {
                me.live_tick(false);
                glib::ControlFlow::Continue
            });
            self.st.borrow_mut().live = Some(id);
            if !split {
                self.flash("Live: this area is re-read every second. Keep this window outside of it.");
            }
        }
    }


    fn live_tick(self: &Rc<Self>, force: bool) {
        let (rect, fresh, title) = {
            let st = self.st.borrow();
            if st.live_busy {
                return;
            }
            let doc_region = match st.doc.as_ref().map(|d| &d.source) {
                Some(Source::Region(r)) => Some(*r),
                _ => None,
            };
            match (&st.split, doc_region) {
                // split screen whose first reading hasn't happened yet (e.g. the panel was in the way)
                (Some(sp), r) if r != Some(sp.orig) => (sp.orig, true, Some(format!("Screen: {}", sp.name))),
                (_, Some(r)) => (r, force, None),
                _ => return,
            }
        };
        self.read_region(rect, fresh, title);
    }

    /// Capture a screen rectangle, OCR it and show it. `fresh` = new document (else: update
    /// the current one in place, only if the text changed).
    fn read_region(self: &Rc<Self>, rect: (i32, i32, i32, i32), fresh: bool, title: Option<String>) {
        if !x11::full_access() {
            return;
        }
        if app::own_window_overlaps(rect) {
            // never read our own reader or popup back in
            let warn = {
                let mut st = self.st.borrow_mut();
                match st.split.as_mut() {
                    Some(sp) if !sp.warned => {
                        sp.warned = true;
                        true
                    }
                    Some(_) => false,
                    None => fresh,
                }
            };
            if warn {
                self.flash("A DinoReads window covers the screen area being read. Move it aside.");
            }
            if fresh {
                self.set_busy(None);
            }
            return;
        }
        let Some(img) = x11::capture(rect.0, rect.1, rect.2, rect.3) else { return };
        let fp = img.fingerprint();
        {
            let mut st = self.st.borrow_mut();
            if !fresh {
                if fp == st.live_print {
                    st.live_pending = fp;
                    return; // nothing changed since the last reading
                }
                if fp != st.live_pending {
                    st.live_pending = fp; // still scrolling/animating: wait until it settles
                    return;
                }
            }
            st.live_print = fp;
            st.live_pending = fp;
            st.live_busy = true;
        }
        let langs = ocr::choose_langs();
        let me = self.clone();
        worker::run(
            move || ocr::run(&img, &langs).map(|w| ocr::paragraphs(&w)),
            move |res| {
                me.st.borrow_mut().live_busy = false;
                if fresh {
                    me.set_busy(None);
                }
                let paras = match res {
                    Ok(p) => p,
                    Err(e) => {
                        me.flash(&e);
                        return;
                    }
                };
                if !fresh {
                    if paras.is_empty() {
                        return;
                    }
                    let same = me.st.borrow().paras.iter().map(|p| p.orig.as_str()).eq(paras.iter().map(|p| p.text.as_str()));
                    if same {
                        return;
                    }
                }
                let mut doc = doc::from_ocr("", paras, Source::Region(rect), Some((rect.0, rect.1)));
                {
                    let st = me.st.borrow();
                    match (&title, st.doc.as_ref()) {
                        (Some(t), _) => doc.title = t.clone(),
                        (None, Some(d)) => {
                            doc.key = d.key.clone();
                            doc.title = d.title.clone();
                        }
                        (None, None) => doc.title = "Screen text".into(),
                    }
                }
                let empty = doc.paras.is_empty();
                me.load_doc(doc, fresh);
                if fresh && empty {
                    me.flash("No text on that screen yet. The panel updates as soon as text appears.");
                }
            },
        );
    }

    // ------------------------------------------------------------ split screen

    /// Follow a screen area live with the panel placed at `panel` (both in root pixels).
    pub fn start_split(self: &Rc<Self>, orig: (i32, i32, i32, i32), panel: (i32, i32, i32, i32), hide_original: bool, name: String) {
        self.stop_split();
        let restore_original = hide_original;
        if hide_original {
            self.split_override.set(true);
            self.orig_btn.set_active(false);
        }
        {
            let mut st = self.st.borrow_mut();
            st.split = Some(Split { orig, panel, restore_original, name: name.clone(), warned: false });
            st.live_print = 0;
            st.live_pending = 0;
        }
        self.split_btn.set_visible(true);
        if self.win.is_maximized() {
            self.win.unmaximize();
        }
        if self.win.is_fullscreen() {
            self.win.unfullscreen();
        }
        self.present();
        self.set_busy(Some(format!("Reading the {name}…")));
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(120), move || me.place_panel());
        // a second time, in case the window manager animated or re-placed the window
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(450), move || me.place_panel());
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(800), move || {
            let Some(orig) = me.st.borrow().split.as_ref().map(|s| s.orig) else { return };
            me.read_region(orig, true, Some(format!("Screen: {name}")));
            if me.live_btn.is_active() {
                me.set_live(true); // restart with the split-screen interval
            } else {
                me.live_btn.set_active(true);
            }
        });
        let me = self.clone();
        let id = glib::timeout_add_local(Duration::from_millis(180), move || {
            me.pointer_sync();
            glib::ControlFlow::Continue
        });
        self.st.borrow_mut().pointer_timer = Some(id);
    }

    fn place_panel(&self) {
        let Some(panel) = self.st.borrow().split.as_ref().map(|s| s.panel) else { return };
        if let Some(xs) = self.win.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) {
            x11::tile(xs.xid() as u32, panel);
        }
    }

    pub fn stop_split(self: &Rc<Self>) {
        let Some(split) = self.st.borrow_mut().split.take() else { return };
        if let Some(id) = self.st.borrow_mut().pointer_timer.take() {
            id.remove();
        }
        crate::split::hide_frame(1);
        self.split_btn.set_visible(false);
        if self.live_btn.is_active() {
            self.live_btn.set_active(false);
        }
        if split.restore_original {
            let saved = settings::get().show_original;
            self.orig_btn.set_active(saved);
            self.show_orig.set(saved);
            self.split_override.set(false);
            self.refresh_bound();
        }
        self.flash(&format!("Stopped following the {}. The last reading stays here.", split.name));
    }

    /// With Hover on: pointing at text on the translated screen highlights its translation.
    fn pointer_sync(self: &Rc<Self>) {
        if !self.hover.get() {
            return;
        }
        let Some(orig) = self.st.borrow().split.as_ref().map(|s| s.orig) else { return };
        let Some((px, py)) = x11::pointer() else { return };
        let inside = |r: (i32, i32, i32, i32)| px >= r.0 && py >= r.1 && px < r.0 + r.2 && py < r.1 + r.3;
        if !inside(orig) {
            return;
        }
        let (hit, old, visible) = {
            let st = self.st.borrow();
            let hit = st.paras.iter().position(|p| p.rect.is_some_and(|r| inside((r.0 - 4, r.1 - 4, r.2 + 8, r.3 + 8))));
            let visible = hit.is_some_and(|i| st.bound.contains_key(&i));
            (hit, st.current, visible)
        };
        let Some(i) = hit else { return };
        if old == Some(i) {
            return;
        }
        self.st.borrow_mut().current = Some(i);
        if let Some(o) = old {
            self.render(o);
        }
        self.render(i);
        if !visible {
            self.scroll_to(i);
        }
    }

    fn show_help(&self) {
        let mut m = String::from("<b>Anywhere on your desktop</b>\n");
        for (_, name, _, key) in system::SHORTCUTS {
            m.push_str(&format!("  {}  —  {}\n", system::pretty_key(key), glib::markup_escape_text(name.trim_start_matches("DinoReads: "))));
        }
        m.push_str(
            "\n<b>In the reader</b>\n  Ctrl+O  open a file\n  Ctrl+Shift+V  translate the clipboard\n  Ctrl+F  search (Enter / Shift+Enter: next / previous)\n  Ctrl+H  highlight the selection\n  Ctrl+B  bookmark the paragraph\n  Ctrl+D  save the selection to vocabulary\n  Ctrl+L  library\n  Ctrl+E  export bilingual Markdown\n  Ctrl+R  re-read the screen area\n  Ctrl+ + / −  text size\n  F5  re-translate\n\nRight-click selected text for more actions.",
        );
        let d = compat::AlertDialogCompat::new(&self.win, "");
        d.set_markup(&m);
        d.show();
    }
}

/// Minimal message window that works on every GTK 4 version (AlertDialog needs 4.10).
mod compat {
    use gtk::prelude::*;
    pub struct AlertDialogCompat {
        win: gtk::Window,
        label: gtk::Label,
    }
    impl AlertDialogCompat {
        pub fn new(parent: &impl IsA<gtk::Window>, msg: &str) -> Self {
            let win = gtk::Window::builder().modal(true).transient_for(parent).title("DinoReads").resizable(false).build();
            let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
            for m in [&b] {
                m.set_margin_top(18);
                m.set_margin_bottom(14);
                m.set_margin_start(20);
                m.set_margin_end(20);
            }
            let label = gtk::Label::new(Some(msg));
            label.set_wrap(true);
            label.set_max_width_chars(70);
            label.set_xalign(0.0);
            label.set_selectable(true);
            let ok = gtk::Button::with_label("OK");
            ok.set_halign(gtk::Align::End);
            ok.add_css_class("suggested-action");
            let w = win.clone();
            ok.connect_clicked(move |_| w.close());
            b.append(&label);
            b.append(&ok);
            win.set_child(Some(&b));
            AlertDialogCompat { win, label }
        }
        pub fn set_markup(&self, m: &str) {
            self.label.set_markup(m);
        }
        pub fn show(&self) {
            self.win.present();
        }
    }
}
