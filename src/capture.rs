//! Screen images: an RGB buffer type, OCR pre-processing, and the Wayland
//! screenshot portal (used where X11 capture can't see other apps' windows).

use gtk::prelude::*;
use gtk::{gdk_pixbuf, gio, glib};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<u8>,
}

impl Image {
    pub fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Image {
        let x0 = x.clamp(0, self.w as i32) as usize;
        let y0 = y.clamp(0, self.h as i32) as usize;
        let x1 = (x + w).clamp(0, self.w as i32) as usize;
        let y1 = (y + h).clamp(0, self.h as i32) as usize;
        let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let mut rgb = Vec::with_capacity(cw * ch * 3);
        for row in y0..y1 {
            let s = (row * self.w as usize + x0) * 3;
            rgb.extend_from_slice(&self.rgb[s..s + cw * 3]);
        }
        Image { w: cw as u32, h: ch as u32, rgb }
    }

    /// Cheap fingerprint used by live mode to skip OCR when nothing changed.
    pub fn fingerprint(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        let step = (self.rgb.len() / 20_000).max(1);
        for b in self.rgb.iter().step_by(step) {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^ ((self.w as u64) << 32 | self.h as u64)
    }

    /// Grayscale, dark-mode inversion and 2x upscaling for small text, written as PGM.
    /// Returns the scale factor applied.
    pub fn write_for_ocr(&self, path: &Path) -> std::io::Result<f32> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut gray: Vec<u8> = self
            .rgb
            .chunks_exact(3)
            .map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8)
            .collect();
        let mean = if gray.is_empty() { 255 } else { gray.iter().map(|&g| g as u64).sum::<u64>() / gray.len() as u64 };
        if mean < 110 {
            for g in gray.iter_mut() {
                *g = 255 - *g; // light text on dark background
            }
        }
        // screen text is small: 2x helps a lot, and stays fast up to ~2560x1600 (4K screens are usually HiDPI-scaled)
        let upscale = w * h <= 4_200_000;
        let (ow, oh, data) = if upscale { (w * 2, h * 2, upscale2(&gray, w, h)) } else { (w, h, gray) };
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        write!(f, "P5\n{ow} {oh}\n255\n")?;
        f.write_all(&data)?;
        f.flush()?;
        Ok(if upscale { 2.0 } else { 1.0 })
    }

    pub fn to_cairo(&self) -> Option<gtk::cairo::ImageSurface> {
        let (w, h) = (self.w as i32, self.h as i32);
        let stride = gtk::cairo::Format::ARgb32.stride_for_width(self.w).ok()?;
        let mut data = vec![0u8; stride as usize * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let s = (y * w as usize + x) * 3;
                let d = y * stride as usize + x * 4;
                data[d] = self.rgb[s + 2];
                data[d + 1] = self.rgb[s + 1];
                data[d + 2] = self.rgb[s];
                data[d + 3] = 255;
            }
        }
        gtk::cairo::ImageSurface::create_for_data(data, gtk::cairo::Format::ARgb32, w, h, stride).ok()
    }

    pub fn from_file(path: &Path) -> Option<Image> {
        let pb = gdk_pixbuf::Pixbuf::from_file(path).ok()?;
        let (w, h) = (pb.width() as usize, pb.height() as usize);
        let n = pb.n_channels() as usize;
        let stride = pb.rowstride() as usize;
        let bytes = pb.read_pixel_bytes();
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let i = y * stride + x * n;
                if i + 2 >= bytes.len() {
                    return None;
                }
                rgb.extend_from_slice(&bytes[i..i + 3]);
            }
        }
        Some(Image { w: w as u32, h: h as u32, rgb })
    }
}

fn upscale2(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (ow, oh) = (w * 2, h * 2);
    let mut out = vec![0u8; ow * oh];
    for oy in 0..oh {
        let fy = ((oy as f32 + 0.5) / 2.0 - 0.5).max(0.0);
        let y0 = (fy as usize).min(h - 1);
        let y1 = (y0 + 1).min(h - 1);
        let ty = fy - y0 as f32;
        for ox in 0..ow {
            let fx = ((ox as f32 + 0.5) / 2.0 - 0.5).max(0.0);
            let x0 = (fx as usize).min(w - 1);
            let x1 = (x0 + 1).min(w - 1);
            let tx = fx - x0 as f32;
            let a = src[y0 * w + x0] as f32;
            let b = src[y0 * w + x1] as f32;
            let c = src[y1 * w + x0] as f32;
            let d = src[y1 * w + x1] as f32;
            let v = a * (1.0 - tx) * (1.0 - ty) + b * tx * (1.0 - ty) + c * (1.0 - tx) * ty + d * tx * ty;
            out[oy * ow + ox] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Take a screenshot through xdg-desktop-portal (Wayland). With `interactive`, the desktop
/// lets the user pick an area or window. `done` gets the saved image path, or None.
pub fn portal_screenshot(interactive: bool, done: impl FnOnce(Option<PathBuf>) + 'static) {
    let done = std::rc::Rc::new(std::cell::RefCell::new(Some(Box::new(done) as Box<dyn FnOnce(Option<PathBuf>)>)));
    let finish = {
        let done = done.clone();
        move |p: Option<PathBuf>| {
            if let Some(f) = done.borrow_mut().take() {
                f(p);
            }
        }
    };
    let conn = match gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dinoreads: no session bus: {e}");
            finish(None);
            return;
        }
    };
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let token = format!("dinoreads{}", COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let sender = conn.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");

    let sub: std::rc::Rc<std::cell::RefCell<Option<gio::SignalSubscription>>> = Default::default();
    let finish = std::rc::Rc::new(std::cell::RefCell::new(Some(finish)));
    let s = conn.subscribe_to_signal(
        Some("org.freedesktop.portal.Desktop"),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        {
            let sub = sub.clone();
            let finish = finish.clone();
            move |sig| {
                let params = sig.parameters;
                let code = params.child_value(0).get::<u32>().unwrap_or(2);
                let uri = glib::VariantDict::new(Some(&params.child_value(1)))
                    .lookup::<String>("uri")
                    .ok()
                    .flatten();
                let path = if code == 0 { uri.and_then(|u| gio::File::for_uri(&u).path()) } else { None };
                if let Some(f) = finish.borrow_mut().take() {
                    f(path);
                }
                sub.borrow_mut().take();
            }
        },
    );
    *sub.borrow_mut() = Some(s);

    let opts = glib::VariantDict::new(None);
    opts.insert("handle_token", token.as_str());
    opts.insert("interactive", interactive);
    let args = glib::Variant::tuple_from_iter([String::new().to_variant(), opts.end()]);
    conn.call(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        None::<&gio::Cancellable>,
        move |res| {
            if let Err(e) = res {
                eprintln!("dinoreads: screenshot portal failed: {e}");
                if let Some(f) = finish.borrow_mut().take() {
                    f(None);
                }
                sub.borrow_mut().take();
            }
        },
    );
}


