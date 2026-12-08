//! Full-screen overlay to pick a screen area (X11): drag a rectangle, click a window,
//! Enter for the whole screen, Esc to cancel. Works on a frozen screenshot.

use crate::capture::Image;
use crate::{app, x11};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

pub type Rect = (i32, i32, i32, i32);
type Done = Box<dyn FnOnce(Option<(Image, Rect)>)>;

struct Sel {
    start: Option<(f64, f64)>,
    cur: (f64, f64),
    hover: Option<Rect>,
    done: Option<Done>,
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = (a.0 + a.2).min(b.0 + b.2);
    let y1 = (a.1 + a.3).min(b.1 + b.3);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

pub fn select(done: impl FnOnce(Option<(Image, Rect)>) + 'static) {
    let Some(display) = gdk::Display::default() else {
        done(None);
        return;
    };
    let (px, py) = x11::pointer().unwrap_or((0, 0));
    let monitors = display.monitors();
    let mut chosen: Option<(gdk::Monitor, Rect, i32)> = None;
    for i in 0..monitors.n_items() {
        let Some(m) = monitors.item(i).and_downcast::<gdk::Monitor>() else { continue };
        let g = m.geometry();
        let sc = m.scale_factor().max(1);
        let r = (g.x() * sc, g.y() * sc, g.width() * sc, g.height() * sc);
        let hit = contains(r, px, py);
        if hit || chosen.is_none() {
            chosen = Some((m, r, sc));
        }
        if hit {
            break;
        }
    }
    let Some((monitor, mrect, scale)) = chosen else {
        done(None);
        return;
    };
    // Window list and screenshot are taken before the overlay appears.
    let windows = x11::window_rects();
    let Some(shot) = x11::capture(mrect.0, mrect.1, mrect.2, mrect.3) else {
        done(None);
        return;
    };
    let Some(surface) = shot.to_cairo() else {
        done(None);
        return;
    };
    let shot = Rc::new(shot);
    let sel = Rc::new(RefCell::new(Sel { start: None, cur: (0.0, 0.0), hover: None, done: Some(Box::new(done)) }));

    let win = gtk::Window::new();
    win.set_decorated(false);
    win.set_title(Some("DinoReads — select an area"));
    if let Some(app) = app::application() {
        win.set_application(Some(&app));
    }
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_focusable(true);
    area.set_cursor_from_name(Some("crosshair"));
    win.set_child(Some(&area));

    let scalef = scale as f64;
    // device rect (relative to monitor) -> logical drawing coordinates
    let to_logical = move |r: Rect| -> (f64, f64, f64, f64) {
        (
            (r.0 - mrect.0) as f64 / scalef,
            (r.1 - mrect.1) as f64 / scalef,
            r.2 as f64 / scalef,
            r.3 as f64 / scalef,
        )
    };
    {
        let sel = sel.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let _ = cr.save();
            cr.scale(1.0 / scalef, 1.0 / scalef);
            let _ = cr.set_source_surface(&surface, 0.0, 0.0);
            let _ = cr.paint();
            let _ = cr.restore();
            let s = sel.borrow();
            let rect = match s.start {
                Some((x0, y0)) => {
                    let (x1, y1) = s.cur;
                    Some((x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()))
                }
                None => s.hover.map(to_logical),
            };
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.42);
            cr.rectangle(0.0, 0.0, w as f64, h as f64);
            if let Some((x, y, rw, rh)) = rect {
                cr.rectangle(x, y, rw, rh);
                cr.set_fill_rule(cairo::FillRule::EvenOdd);
            }
            let _ = cr.fill();
            if let Some((x, y, rw, rh)) = rect {
                cr.set_source_rgba(0.21, 0.52, 0.89, 1.0);
                cr.set_line_width(2.0);
                if s.start.is_none() {
                    cr.set_dash(&[6.0, 4.0], 0.0);
                }
                cr.rectangle(x + 1.0, y + 1.0, (rw - 2.0).max(1.0), (rh - 2.0).max(1.0));
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
            // hint
            let hint = "Drag to select an area  ·  Click a window  ·  Enter: whole screen  ·  Esc: cancel";
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(15.0);
            if let Ok(ext) = cr.text_extents(hint) {
                let bx = (w as f64 - ext.width()) / 2.0 - 16.0;
                let by = 24.0;
                cr.set_source_rgba(0.1, 0.1, 0.1, 0.85);
                cr.rectangle(bx, by, ext.width() + 32.0, 36.0);
                let _ = cr.fill();
                cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
                cr.move_to(bx + 16.0, by + 24.0);
                let _ = cr.show_text(hint);
            }
        });
    }

    let finish: Rc<dyn Fn(Option<Rect>)> = {
        let sel = sel.clone();
        let win = win.clone();
        let shot = shot.clone();
        Rc::new(move |r: Option<Rect>| {
            let Some(done) = sel.borrow_mut().done.take() else { return };
            win.close();
            let result = r.and_then(|r| intersect(r, mrect)).map(|r| {
                let img = shot.crop(r.0 - mrect.0, r.1 - mrect.1, r.2, r.3);
                (img, r)
            });
            // let the overlay disappear before heavy work starts
            glib::idle_add_local_once(move || done(result.filter(|(i, _)| i.w >= 8 && i.h >= 8)));
        })
    };

    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    {
        let sel = sel.clone();
        let area2 = area.clone();
        drag.connect_drag_begin(move |_, x, y| {
            let mut s = sel.borrow_mut();
            s.start = Some((x, y));
            s.cur = (x, y);
            area2.queue_draw();
        });
    }
    {
        let sel = sel.clone();
        let area2 = area.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            let mut s = sel.borrow_mut();
            if let Some((x0, y0)) = s.start {
                s.cur = (x0 + dx, y0 + dy);
            }
            area2.queue_draw();
        });
    }
    {
        let sel = sel.clone();
        let finish = finish.clone();
        drag.connect_drag_end(move |_, dx, dy| {
            let (start, hover) = {
                let s = sel.borrow();
                (s.start, s.hover)
            };
            let Some((x0, y0)) = start else { return };
            if dx.abs() < 5.0 && dy.abs() < 5.0 {
                // a click: use the window under the pointer
                let dev = (mrect.0 + (x0 * scalef) as i32, mrect.1 + (y0 * scalef) as i32);
                let r = x11::rect_at(&windows, dev.0, dev.1).or(hover).unwrap_or(mrect);
                finish(Some(r));
            } else {
                let (x1, y1) = (x0 + dx, y0 + dy);
                let r = (
                    mrect.0 + (x0.min(x1) * scalef) as i32,
                    mrect.1 + (y0.min(y1) * scalef) as i32,
                    ((dx.abs()) * scalef) as i32,
                    ((dy.abs()) * scalef) as i32,
                );
                finish(Some(r));
            }
        });
    }
    area.add_controller(drag);

    let motion = gtk::EventControllerMotion::new();
    {
        let sel = sel.clone();
        let area2 = area.clone();
        let windows = x11::window_rects();
        motion.connect_motion(move |_, x, y| {
            let mut s = sel.borrow_mut();
            if s.start.is_some() {
                return;
            }
            let dev = (mrect.0 + (x * scalef) as i32, mrect.1 + (y * scalef) as i32);
            let h = x11::rect_at(&windows, dev.0, dev.1).and_then(|r| intersect(r, mrect));
            if h != s.hover {
                s.hover = h;
                area2.queue_draw();
            }
        });
    }
    area.add_controller(motion);

    let right = gtk::GestureClick::new();
    right.set_button(3);
    {
        let finish = finish.clone();
        right.connect_pressed(move |_, _, _, _| finish(None));
    }
    area.add_controller(right);

    let keys = gtk::EventControllerKey::new();
    {
        let finish = finish.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            match key {
                gdk::Key::Escape => finish(None),
                gdk::Key::Return | gdk::Key::KP_Enter => finish(Some(mrect)),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }
    win.add_controller(keys);
    {
        let finish = finish.clone();
        win.connect_close_request(move |_| {
            finish(None);
            glib::Propagation::Proceed
        });
    }

    // Size and place it ourselves too, for window managers that ignore fullscreen requests.
    win.set_default_size(mrect.2 / scale, mrect.3 / scale);
    win.connect_map(move |w| {
        let w = w.clone();
        glib::idle_add_local_once(move || {
            if let Some(xs) = w.surface().and_then(|s| s.downcast::<gdk4_x11::X11Surface>().ok()) {
                let xid = xs.xid() as u32;
                x11::move_window(xid, mrect.0, mrect.1);
                x11::set_above(xid);
            }
        });
    });
    win.fullscreen_on_monitor(&monitor);
    win.present();
    area.grab_focus();
}
