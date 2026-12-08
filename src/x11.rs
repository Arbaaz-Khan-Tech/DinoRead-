//! Direct X11 access (pure Rust, no libX11): pointer position, screen capture,
//! finding the window under the pointer, and placing our popup windows.

use crate::capture::Image;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask, ImageFormat, MapState,
    PropMode, Window,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

struct X {
    conn: RustConnection,
    root: Window,
    atoms: Mutex<HashMap<&'static str, u32>>,
}

fn x() -> Option<&'static X> {
    static X_: OnceLock<Option<X>> = OnceLock::new();
    X_.get_or_init(|| {
        std::env::var_os("DISPLAY")?;
        let (conn, screen) = RustConnection::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        Some(X { conn, root, atoms: Mutex::new(HashMap::new()) })
    })
    .as_ref()
}

fn atom(x: &X, name: &'static str) -> Option<u32> {
    let mut m = x.atoms.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = m.get(name) {
        return Some(*a);
    }
    let a = x.conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom;
    m.insert(name, a);
    Some(a)
}

/// True when we can talk to an X server (X11 session or XWayland).
pub fn available() -> bool {
    x().is_some()
}

/// Screen capture and pointer tracking only see everything on a real X11 session.
pub fn full_access() -> bool {
    available() && !crate::settings::is_wayland_session()
}

pub fn pointer() -> Option<(i32, i32)> {
    let x = x()?;
    let r = x.conn.query_pointer(x.root).ok()?.reply().ok()?;
    Some((r.root_x as i32, r.root_y as i32))
}

/// Is the left mouse button held (user still dragging a selection)?
pub fn button1_down() -> bool {
    x().and_then(|x| x.conn.query_pointer(x.root).ok()?.reply().ok())
        .map(|r| u16::from(r.mask) & 0x100 != 0)
        .unwrap_or(false)
}

pub fn screen_size() -> Option<(i32, i32)> {
    let x = x()?;
    let g = x.conn.get_geometry(x.root).ok()?.reply().ok()?;
    Some((g.width as i32, g.height as i32))
}

/// Grab a rectangle of the screen (root window coordinates, device pixels).
pub fn capture(rx: i32, ry: i32, rw: i32, rh: i32) -> Option<Image> {
    let x = x()?;
    let (sw, sh) = screen_size()?;
    let x0 = rx.clamp(0, sw - 1);
    let y0 = ry.clamp(0, sh - 1);
    let w = (rw - (x0 - rx)).min(sw - x0);
    let h = (rh - (y0 - ry)).min(sh - y0);
    if w <= 0 || h <= 0 {
        return None;
    }
    let reply = x
        .conn
        .get_image(ImageFormat::Z_PIXMAP, x.root, x0 as i16, y0 as i16, w as u16, h as u16, !0)
        .ok()?
        .reply()
        .ok()?;
    let bpp = x
        .conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == reply.depth)
        .map(|f| f.bits_per_pixel)
        .unwrap_or(32);
    if bpp != 32 {
        eprintln!("dinoreads: unsupported X11 pixel format ({bpp} bpp)");
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let stride = reply.data.len() / h.max(1);
    if stride < w * 4 {
        return None;
    }
    let mut rgb = Vec::with_capacity(w * h * 3);
    for row in 0..h {
        let line = &reply.data[row * stride..row * stride + w * 4];
        for px in line.chunks_exact(4) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]); // BGRX -> RGB
        }
    }
    Some(Image { w: w as u32, h: h as u32, rgb })
}

fn prop32(x: &X, win: Window, name: &'static str, ty: AtomEnum) -> Vec<u32> {
    let Some(a) = atom(x, name) else { return vec![] };
    x.conn
        .get_property(false, win, a, ty, 0, 4096)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().map(|v| v.collect()))
        .unwrap_or_default()
}

/// Visible application windows, top-most first, excluding our own (root coordinates).
pub fn window_rects() -> Vec<(i32, i32, i32, i32)> {
    let Some(x) = x() else { return vec![] };
    let me = std::process::id();
    let hidden = atom(x, "_NET_WM_STATE_HIDDEN");
    let list = prop32(x, x.root, "_NET_CLIENT_LIST_STACKING", AtomEnum::WINDOW);
    let mut out = Vec::new();
    for &w in list.iter().rev() {
        let Ok(Ok(attrs)) = x.conn.get_window_attributes(w).map(|c| c.reply()) else { continue };
        if attrs.map_state != MapState::VIEWABLE {
            continue;
        }
        if prop32(x, w, "_NET_WM_PID", AtomEnum::CARDINAL).first() == Some(&me) {
            continue;
        }
        if hidden.is_some_and(|h| prop32(x, w, "_NET_WM_STATE", AtomEnum::ATOM).contains(&h)) {
            continue;
        }
        if let Some(r) = geometry(w) {
            out.push(r);
        }
    }
    out
}

/// On-screen rectangle of a window (without client-side shadows).
pub fn geometry(w: u32) -> Option<(i32, i32, i32, i32)> {
    let x = x()?;
    let g = x.conn.get_geometry(w).ok()?.reply().ok()?;
    let t = x.conn.translate_coordinates(w, x.root, 0, 0).ok()?.reply().ok()?;
    let (mut wx, mut wy, mut ww, mut wh) = (t.dst_x as i32, t.dst_y as i32, g.width as i32, g.height as i32);
    let ext = prop32(x, w, "_GTK_FRAME_EXTENTS", AtomEnum::CARDINAL);
    if ext.len() == 4 {
        wx += ext[0] as i32;
        wy += ext[2] as i32;
        ww -= (ext[0] + ext[1]) as i32;
        wh -= (ext[2] + ext[3]) as i32;
    }
    (ww > 0 && wh > 0).then_some((wx, wy, ww, wh))
}

pub fn rect_at(rects: &[(i32, i32, i32, i32)], px: i32, py: i32) -> Option<(i32, i32, i32, i32)> {
    rects.iter().copied().find(|&(x, y, w, h)| px >= x && py >= y && px < x + w && py < y + h)
}

pub fn move_window(xid: u32, wx: i32, wy: i32) {
    if let Some(x) = x() {
        let _ = x.conn.configure_window(xid, &ConfigureWindowAux::new().x(wx).y(wy));
        let _ = x.conn.flush();
    }
}

/// Ask the window manager to keep a window above others.
pub fn set_above(xid: u32) {
    let Some(x) = x() else { return };
    let (Some(state), Some(above)) = (atom(x, "_NET_WM_STATE"), atom(x, "_NET_WM_STATE_ABOVE")) else { return };
    let ev = ClientMessageEvent::new(32, xid, state, [1, above, 0, 1, 0]);
    let _ = x.conn.send_event(
        false,
        x.root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        ev,
    );
    let _ = x.conn.flush();
}

/// Mark a window as a utility window (no taskbar entry, not in Alt+Tab). Call before mapping.
pub fn set_utility(xid: u32) {
    let Some(x) = x() else { return };
    let (Some(ty), Some(util)) = (atom(x, "_NET_WM_WINDOW_TYPE"), atom(x, "_NET_WM_WINDOW_TYPE_UTILITY")) else {
        return;
    };
    let _ = x.conn.change_property32(PropMode::REPLACE, xid, ty, AtomEnum::ATOM, &[util]);
    let _ = x.conn.flush();
}

/// The focused application window, if it's a normal window of another app.
pub fn active_window() -> Option<u32> {
    let x = x()?;
    let w = *prop32(x, x.root, "_NET_ACTIVE_WINDOW", AtomEnum::WINDOW).first()?;
    if w == 0 || w == x.root {
        return None;
    }
    if prop32(x, w, "_NET_WM_PID", AtomEnum::CARDINAL).first() == Some(&std::process::id()) {
        return None;
    }
    let types = prop32(x, w, "_NET_WM_WINDOW_TYPE", AtomEnum::ATOM);
    for skip in ["_NET_WM_WINDOW_TYPE_DESKTOP", "_NET_WM_WINDOW_TYPE_DOCK"] {
        if atom(x, skip).is_some_and(|a| types.contains(&a)) {
            return None;
        }
    }
    Some(w)
}

fn client_message(x: &X, win: u32, kind: &'static str, data: [u32; 5]) {
    let Some(t) = atom(x, kind) else { return };
    let ev = ClientMessageEvent::new(32, win, t, data);
    let _ = x.conn.send_event(
        false,
        x.root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        ev,
    );
}

/// Un-maximize a window and place it so its visible frame fills `r` (root pixels).
/// Handles both server-side frames and client-side shadows.
pub fn tile(win: u32, r: (i32, i32, i32, i32)) {
    let Some(x) = x() else { return };
    if let (Some(v), Some(h)) = (atom(x, "_NET_WM_STATE_MAXIMIZED_VERT"), atom(x, "_NET_WM_STATE_MAXIMIZED_HORZ")) {
        client_message(x, win, "_NET_WM_STATE", [0, v, h, 2, 0]);
    }
    let frame = prop32(x, win, "_NET_FRAME_EXTENTS", AtomEnum::CARDINAL);
    let gtk = prop32(x, win, "_GTK_FRAME_EXTENTS", AtomEnum::CARDINAL);
    let f = |v: &Vec<u32>, i: usize| v.get(i).copied().unwrap_or(0) as i32;
    let (fl, fr, ft, fb) = if frame.len() == 4 { (f(&frame, 0), f(&frame, 1), f(&frame, 2), f(&frame, 3)) } else { (0, 0, 0, 0) };
    let (gl, gr, gt, gb) = if gtk.len() == 4 { (f(&gtk, 0), f(&gtk, 1), f(&gtk, 2), f(&gtk, 3)) } else { (0, 0, 0, 0) };
    let cx = r.0 + fl - gl;
    let cy = r.1 + ft - gt;
    let cw = (r.2 - fl - fr + gl + gr).max(100);
    let ch = (r.3 - ft - fb + gt + gb).max(100);
    // StaticGravity (10): x/y give the client window's own position; x,y,w,h present; source = pager
    let flags = 10 | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (2 << 12);
    client_message(x, win, "_NET_MOVERESIZE_WINDOW", [flags, cx as u32, cy as u32, cw as u32, ch as u32]);
    let _ = x.conn.flush();
}

/// Move and resize one of our own unmanaged-looking windows directly.
pub fn move_resize(win: u32, r: (i32, i32, i32, i32)) {
    if let Some(x) = x() {
        let _ = x.conn.configure_window(
            win,
            &ConfigureWindowAux::new().x(r.0).y(r.1).width(r.2.max(1) as u32).height(r.3.max(1) as u32),
        );
        let _ = x.conn.flush();
    }
}
