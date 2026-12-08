//! Split screen: translate everything on one screen, with the translation docked next to it
//! (other half of the screen, or the other monitor), like the browser extension's side panel.
//! The panel follows the screen live; hovering text on screen highlights its translation and
//! hovering a translation outlines the original on screen.

use crate::capture::Image;
use crate::{app, ocr, popup, reader, settings, x11};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub type Rect = (i32, i32, i32, i32);

#[derive(Clone)]
pub struct Mon {
    pub connector: String,
    pub name: String,
    pub rect: Rect,
    pub work: Rect,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Layout {
    /// translation on the right half, original on the left half
    Right,
    Left,
    /// translation on another monitor (index into the monitor list)
    Other(usize),
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

/// All monitors, in device pixels, with friendly names ("Laptop screen", "DELL U2419H"...).
pub fn monitors() -> Vec<Mon> {
    // testing aid: DINOREADS_TEST_MONITORS="HDMI-1:0,0,1920,1080;eDP-1:1920,0,1920,1080"
    if let Ok(spec) = std::env::var("DINOREADS_TEST_MONITORS") {
        return spec
            .split(';')
            .filter_map(|m| {
                let (c, g) = m.split_once(':')?;
                let v: Vec<i32> = g.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                let rect = (*v.first()?, *v.get(1)?, *v.get(2)?, *v.get(3)?);
                let name = if c.starts_with("eDP") { "Laptop screen".to_string() } else { "External monitor".to_string() };
                Some(Mon { connector: c.to_string(), name, rect, work: rect })
            })
            .collect();
    }
    let Some(display) = gdk::Display::default() else { return vec![] };
    let list = display.monitors();
    let mut out = Vec::new();
    for i in 0..list.n_items() {
        let Some(m) = list.item(i).and_downcast::<gdk::Monitor>() else { continue };
        let sc = m.scale_factor().max(1);
        let g = m.geometry();
        let rect = (g.x() * sc, g.y() * sc, g.width() * sc, g.height() * sc);
        let work = m
            .downcast_ref::<gdk4_x11::X11Monitor>()
            .map(|x| x.workarea())
            .map(|w| (w.x() * sc, w.y() * sc, w.width() * sc, w.height() * sc))
            .filter(|w| w.2 > 0 && w.3 > 0)
            .unwrap_or(rect);
        let connector = m.connector().map(|c| c.to_string()).unwrap_or_else(|| format!("screen-{i}"));
        let builtin = ["eDP", "LVDS", "DSI"].iter().any(|p| connector.starts_with(p));
        let model = m.model().map(|s| s.to_string()).filter(|s| !s.trim().is_empty());
        let name = if builtin {
            "Laptop screen".to_string()
        } else {
            model.unwrap_or_else(|| "External monitor".into())
        };
        out.push(Mon { connector, name, rect, work });
    }
    out
}

fn thumbnail(img: &Image, max_w: u32) -> gdk::MemoryTexture {
    let scale = (img.w as f32 / max_w as f32).max(1.0);
    let (w, h) = (((img.w as f32 / scale) as u32).max(1), ((img.h as f32 / scale) as u32).max(1));
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let sy = ((y as f32 * scale) as u32).min(img.h - 1);
        for x in 0..w {
            let sx = ((x as f32 * scale) as u32).min(img.w - 1);
            let i = ((sy * img.w + sx) * 3) as usize;
            rgb.extend_from_slice(&img.rgb[i..i + 3]);
        }
    }
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_owned(rgb), (w * 3) as usize)
}

thread_local! {
    static PICKER: RefCell<Option<gtk::Window>> = const { RefCell::new(None) };
}

/// Ask which screen to translate and where the translation goes, then start.
pub fn choose() {
    if !x11::full_access() {
        popup::get().message(
            "Split screen needs X11",
            "Reading another app's screen continuously isn't allowed on Wayland.\nLog in with \"Ubuntu on Xorg\" (gear icon on the login screen) to use split screen.\nRead screen area (Super+Alt+O) still works.",
        );
        return;
    }
    if !ocr::available() {
        popup::get().message("Split screen needs Tesseract", "Install it once with:\n\n    sudo apt install tesseract-ocr");
        return;
    }
    if let Some(w) = PICKER.with(|p| p.borrow().clone()) {
        w.present();
        return;
    }
    // Remember the app the user was looking at before our dialog takes focus.
    let active = x11::active_window();
    let mons = monitors();
    if mons.is_empty() {
        return;
    }
    let shots: Vec<Option<Image>> = mons.iter().map(|m| x11::capture(m.rect.0, m.rect.1, m.rect.2, m.rect.3)).collect();
    let s = settings::get();

    // default screen: last used, else the one with the active window, else the pointer's
    let anchor = active.and_then(x11::geometry).map(|g| (g.0 + g.2 / 2, g.1 + g.3 / 2)).or_else(x11::pointer);
    let default_screen = mons
        .iter()
        .position(|m| m.connector == s.split_monitor)
        .or_else(|| anchor.and_then(|(x, y)| mons.iter().position(|m| contains(m.rect, x, y))))
        .unwrap_or(0);

    let win = gtk::Window::builder().title("Split screen translation").resizable(false).build();
    if let Some(app) = app::application() {
        win.set_application(Some(&app));
    }
    let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
    b.set_margin_top(18);
    b.set_margin_bottom(18);
    b.set_margin_start(20);
    b.set_margin_end(20);

    let h = gtk::Label::new(None);
    h.set_markup("<b>Which screen do you want to translate?</b>");
    h.set_xalign(0.0);
    b.append(&h);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_homogeneous(true);
    let mut screen_btns: Vec<gtk::ToggleButton> = Vec::new();
    for (i, m) in mons.iter().enumerate() {
        let btn = gtk::ToggleButton::new();
        let v = gtk::Box::new(gtk::Orientation::Vertical, 6);
        v.set_margin_top(6);
        v.set_margin_bottom(6);
        if let Some(Some(img)) = shots.get(i) {
            let pic = gtk::Picture::for_paintable(&thumbnail(img, 320));
            pic.set_size_request(300, (300 * m.rect.3 / m.rect.2.max(1)).max(60));
            pic.set_can_shrink(true);
            v.append(&pic);
        }
        let name = gtk::Label::new(None);
        name.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&m.name)));
        v.append(&name);
        let detail = gtk::Label::new(Some(&format!("{} · {}×{}", m.connector, m.rect.2, m.rect.3)));
        detail.add_css_class("sr-dim");
        detail.add_css_class("sr-small");
        v.append(&detail);
        btn.set_child(Some(&v));
        if let Some(first) = screen_btns.first() {
            btn.set_group(Some(first));
        }
        btn.set_active(i == default_screen);
        row.append(&btn);
        screen_btns.push(btn);
    }
    b.append(&row);

    let h2 = gtk::Label::new(None);
    h2.set_markup("<b>Where should the translation appear?</b>");
    h2.set_xalign(0.0);
    h2.set_margin_top(6);
    b.append(&h2);
    let r_right = gtk::CheckButton::with_label("Right half of that screen (original on the left half)");
    let r_left = gtk::CheckButton::with_label("Left half of that screen (original on the right half)");
    let r_other = gtk::CheckButton::with_label("On the other screen, full size");
    r_left.set_group(Some(&r_right));
    r_other.set_group(Some(&r_right));
    b.append(&r_right);
    b.append(&r_left);
    if mons.len() > 1 {
        b.append(&r_other);
    }
    match s.split_layout.as_str() {
        "left" => r_left.set_active(true),
        "other" if mons.len() > 1 => r_other.set_active(true),
        _ => r_right.set_active(true),
    }

    let move_chk = gtk::CheckButton::with_label("Move the window I was using next to the translation");
    move_chk.set_active(s.split_move_window);
    move_chk.set_sensitive(active.is_some());
    if active.is_none() {
        move_chk.set_tooltip_text(Some("No other app window was focused. Arrange your windows yourself."));
    }
    let hide_chk = gtk::CheckButton::with_label("Show only the translation in the panel (the original is right next to it)");
    hide_chk.set_active(s.split_hide_original);
    b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    b.append(&move_chk);
    b.append(&hide_chk);

    let other_label = {
        let r_other = r_other.clone();
        let mons = mons.clone();
        move |screen: usize| {
            if let Some(o) = mons.iter().enumerate().find(|(j, _)| *j != screen).map(|(_, m)| m) {
                r_other.set_label(Some(&format!("On the other screen ({}), full size", o.name)));
            }
        }
    };
    other_label(default_screen);
    for (i, btn) in screen_btns.iter().enumerate() {
        let f = other_label.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                f(i);
            }
        });
    }

    let tip = gtk::Label::new(Some(
        "Scroll and read as usual: the translation follows what's on the screen. With Hover on, pointing at text on the screen highlights its translation, and pointing at a translation outlines it on the screen.",
    ));
    tip.set_wrap(true);
    tip.set_max_width_chars(70);
    tip.set_xalign(0.0);
    tip.add_css_class("sr-dim");
    tip.add_css_class("sr-small");
    b.append(&tip);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let start = gtk::Button::with_label("Start split screen");
    start.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&start);
    b.append(&buttons);
    win.set_child(Some(&b));
    win.set_default_widget(Some(&start));

    {
        let win = win.clone();
        cancel.connect_clicked(move |_| win.close());
    }
    let keys = gtk::EventControllerKey::new();
    {
        let win = win.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                win.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    win.add_controller(keys);
    win.connect_close_request(|_| {
        PICKER.with(|p| p.borrow_mut().take());
        app::maybe_quit();
        glib::Propagation::Proceed
    });
    {
        let win = win.clone();
        start.connect_clicked(move |_| {
            let screen = screen_btns.iter().position(|b| b.is_active()).unwrap_or(0);
            let layout = if r_left.is_active() {
                Layout::Left
            } else if r_other.is_active() && mons.len() > 1 {
                Layout::Other(mons.iter().enumerate().find(|(j, _)| *j != screen).map(|(j, _)| j).unwrap_or(0))
            } else {
                Layout::Right
            };
            let move_win = move_chk.is_active();
            let hide = hide_chk.is_active();
            settings::update(|s| {
                s.split_monitor = mons[screen].connector.clone();
                s.split_layout = match layout {
                    Layout::Left => "left",
                    Layout::Other(_) => "other",
                    Layout::Right => "right",
                }
                .into();
                s.split_move_window = move_win;
                s.split_hide_original = hide;
            });
            win.close();
            let mons = mons.clone();
            // let the dialog disappear before reading the screen
            glib::timeout_add_local_once(Duration::from_millis(200), move || {
                start_split(&mons, screen, layout, if move_win { active } else { None }, hide);
            });
        });
    }
    PICKER.with(|p| *p.borrow_mut() = Some(win.clone()));
    win.present();
}

/// Start with explicit choices (also used by tests / the command line).
pub fn start_split(mons: &[Mon], screen: usize, layout: Layout, move_window: Option<u32>, hide_original: bool) {
    let Some(m) = mons.get(screen) else { return };
    let w = m.work;
    let left = (w.0, w.1, w.2 / 2, w.3);
    let right = (w.0 + w.2 / 2, w.1, w.2 - w.2 / 2, w.3);
    let (orig, panel) = match layout {
        Layout::Right => (left, right),
        Layout::Left => (right, left),
        Layout::Other(j) => (w, mons.get(j).map(|o| o.work).unwrap_or(right)),
    };
    if let Some(xid) = move_window {
        x11::tile(xid, orig);
    }
    reader::get().start_split(orig, panel, hide_original, m.name.clone());
}

// ---------------------------------------------------------------- on-screen frame

struct Frame {
    win: gtk::Window,
    rect: Rect,
    hide: Option<glib::SourceId>,
}

thread_local! {
    static FRAME: RefCell<Option<Rc<RefCell<Frame>>>> = const { RefCell::new(None) };
}

fn frame() -> Option<Rc<RefCell<Frame>>> {
    if let Some(f) = FRAME.with(|f| f.borrow().clone()) {
        return Some(f);
    }
    let display = gdk::Display::default()?;
    if !display.is_composited() {
        return None; // without a compositor the window couldn't be see-through
    }
    let win = gtk::Window::new();
    win.set_decorated(false);
    win.add_css_class("sr-frame");
    win.set_can_target(false);
    win.set_focusable(false);
    let area = gtk::DrawingArea::new();
    area.set_draw_func(|_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let r = 8.0;
        cr.new_sub_path();
        cr.arc(w - r - 2.0, r + 2.0, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(w - r - 2.0, h - r - 2.0, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(r + 2.0, h - r - 2.0, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        cr.arc(r + 2.0, r + 2.0, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
        cr.close_path();
        cr.set_source_rgba(0.98, 0.78, 0.1, 0.16);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(0.95, 0.6, 0.0, 0.95);
        cr.set_line_width(3.0);
        let _ = cr.stroke();
    });
    win.set_child(Some(&area));
    let f = Rc::new(RefCell::new(Frame { win: win.clone(), rect: (0, 0, 1, 1), hide: None }));
    win.connect_realize(|w| {
        if let Some(xs) = w.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) {
            x11::set_utility(xs.xid() as u32);
            xs.set_skip_taskbar_hint(true);
            xs.set_skip_pager_hint(true);
            xs.set_user_time(0);
        }
    });
    {
        let f = f.clone();
        win.connect_map(move |w| {
            let w = w.clone();
            let f = f.clone();
            glib::idle_add_local_once(move || {
                if let Some(s) = w.surface() {
                    // clicks pass straight through to the app underneath
                    s.set_input_region(Some(&cairo::Region::create()));
                }
                if let Some(xs) = w.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) {
                    x11::move_resize(xs.xid() as u32, f.borrow().rect);
                    x11::set_above(xs.xid() as u32);
                }
            });
        });
    }
    FRAME.with(|c| *c.borrow_mut() = Some(f.clone()));
    Some(f)
}

/// Outline a rectangle of the screen. `ms` = hide automatically after that long.
pub fn show_frame(r: Rect, ms: Option<u64>) {
    let Some(f) = frame() else { return };
    let pad = 5;
    let r = (r.0 - pad, r.1 - pad, r.2 + 2 * pad, r.3 + 2 * pad);
    let win = {
        let mut fr = f.borrow_mut();
        if let Some(id) = fr.hide.take() {
            id.remove();
        }
        fr.rect = r;
        fr.win.clone()
    };
    if win.is_visible() {
        if let Some(xs) = win.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) {
            x11::move_resize(xs.xid() as u32, r);
        }
    } else {
        win.set_default_size(r.2, r.3);
        if let Some(xs) = win.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) {
            xs.set_user_time(0);
        }
        win.present();
    }
    if let Some(ms) = ms {
        let f2 = f.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            let w = {
                let mut fr = f2.borrow_mut();
                fr.hide = None;
                fr.win.clone()
            };
            w.set_visible(false);
        });
        f.borrow_mut().hide = Some(id);
    }
}

/// Hide the outline shortly (so moving between rows doesn't flicker).
pub fn hide_frame(delay_ms: u64) {
    let Some(f) = FRAME.with(|f| f.borrow().clone()) else { return };
    if let Some(id) = f.borrow_mut().hide.take() {
        id.remove();
    }
    let f2 = f.clone();
    let id = glib::timeout_add_local_once(Duration::from_millis(delay_ms.max(1)), move || {
        let w = {
            let mut fr = f2.borrow_mut();
            fr.hide = None;
            fr.win.clone()
        };
        w.set_visible(false);
    });
    f.borrow_mut().hide = Some(id);
}
