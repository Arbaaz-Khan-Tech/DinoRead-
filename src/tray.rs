//! Tray icon (StatusNotifierItem, shown by Ubuntu's AppIndicator extension, KDE, XFCE...).

use crate::app::Cmd;
use ksni::blocking::{Handle, TrayMethods};

pub struct SrTray {
    pub tx: async_channel::Sender<Cmd>,
    pub watch: bool,
    pub icons: Vec<ksni::Icon>,
}

impl SrTray {
    fn send(&self, c: Cmd) {
        let _ = self.tx.send_blocking(c);
    }
}

impl ksni::Tray for SrTray {
    fn id(&self) -> String {
        "dinoreads".into()
    }
    fn title(&self) -> String {
        "DinoReads".into()
    }
    fn icon_name(&self) -> String {
        "dinoreads".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "DinoReads".into(),
            description: "Translate text in any window".into(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Cmd::Reader);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let item = |label: &str, cmd: Cmd| -> ksni::MenuItem<Self> {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |t: &mut Self| t.send(cmd.clone())),
                ..Default::default()
            }
            .into()
        };
        vec![
            item("Translate selected text\tSuper+Alt+T", Cmd::Selection),
            item("Translate a screen area (OCR)\tSuper+Alt+O", Cmd::Ocr),
            item("Translate the line under the mouse\tSuper+Alt+W", Cmd::Cursor),
            item("Split screen: translate a whole screen\tSuper+Alt+P", Cmd::Split),
            item("Translate the clipboard", Cmd::Clipboard),
            MenuItem::Separator,
            CheckmarkItem {
                label: "Auto-translate any selected text".into(),
                checked: self.watch,
                activate: Box::new(|t: &mut Self| {
                    t.watch = !t.watch;
                    t.send(Cmd::Watch(t.watch));
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            item("Open reader", Cmd::Reader),
            item("Library", Cmd::Library),
            item("Preferences", Cmd::Prefs),
            MenuItem::Separator,
            item("Quit", Cmd::Quit),
        ]
    }
}

pub fn start(tx: async_channel::Sender<Cmd>, watch: bool, icons: Vec<ksni::Icon>) -> Result<Handle<SrTray>, String> {
    SrTray { tx, watch, icons }.spawn().map_err(|e| e.to_string())
}

/// PNG -> ARGB32 (network byte order) for the tray protocol.
pub fn icon_from_png(png: &'static [u8]) -> Option<ksni::Icon> {
    use gtk::{gdk_pixbuf, gio, glib};
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(png));
    let pb = gdk_pixbuf::Pixbuf::from_stream(&stream, None::<&gio::Cancellable>).ok()?;
    let (w, h, n, stride) = (pb.width() as usize, pb.height() as usize, pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let mut data = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let i = y * stride + x * n;
            let a = if n == 4 { bytes[i + 3] } else { 255 };
            data.extend_from_slice(&[a, bytes[i], bytes[i + 1], bytes[i + 2]]);
        }
    }
    Some(ksni::Icon { width: w as i32, height: h as i32, data })
}
