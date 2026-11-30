//! Screen sharing: capture the screen, compress it as H.264 video and hand the
//! pieces to the network; viewers decode them. No server is involved: the
//! picture goes straight from the sharer to the people watching, over the same
//! gossip rooms as voice (encrypted with the server key in user servers).
//!
//! Capture, per system:
//! * Windows 10/11 — GDI (BitBlt of the main monitor).
//! * Linux, X11 — the X server's GetImage (one monitor, via RandR).
//! * Linux, Wayland: Hyprland, Sway, river, Wayfire… — wlr-screencopy.
//! * Linux, Wayland: GNOME, KDE — the desktop portal's screenshot call (slower,
//!   a few frames a second; the desktop may ask once for permission).
//!
//! `CYBERCORD_TEST_SCREEN=1` draws a moving test picture instead, so the whole
//! chain can be tried on a machine without a display.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One captured picture: 4 bytes per pixel, B G R A (A ignored), no padding.
pub struct Shot {
    pub w: usize,
    pub h: usize,
    pub bgra: Vec<u8>,
}

/// One compressed piece of video.
#[derive(Debug, Clone)]
pub struct Encoded {
    pub seq: u32,
    pub key: bool,
    pub w: u16,
    pub h: u16,
    pub data: Vec<u8>,
}

/// How to share: smooth (more frames) or sharp (more pixels, for text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Smooth,
    Sharp,
}

impl Quality {
    pub fn from_u8(v: u8) -> Self {
        if v == 1 {
            Quality::Sharp
        } else {
            Quality::Smooth
        }
    }
    /// (largest width, frames per second, bits per second)
    fn params(self) -> (usize, u32, u32) {
        match self {
            Quality::Smooth => (1280, 15, 1_400_000),
            Quality::Sharp => (1920, 8, 2_200_000),
        }
    }
}

pub fn test_screen() -> bool {
    std::env::var("CYBERCORD_TEST_SCREEN").map(|v| v == "1").unwrap_or(false)
}

trait Grabber {
    fn grab(&mut self) -> Result<Shot, String>;
}

/// Open the right capture for this system (`monitor`: 0 = main).
fn open(monitor: usize) -> Result<Box<dyn Grabber>, String> {
    if test_screen() {
        return Ok(Box::new(TestPicture { t: 0.0 }));
    }
    #[cfg(target_os = "linux")]
    {
        let mut why = Vec::new();
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            match wlr::Wlr::new(monitor) {
                Ok(g) => return Ok(Box::new(g)),
                Err(e) => why.push(e),
            }
            match portal::Portal::new() {
                Ok(g) => return Ok(Box::new(g)),
                Err(e) => why.push(e),
            }
        }
        if std::env::var_os("DISPLAY").is_some() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            match x11::X11::new(monitor) {
                Ok(g) => return Ok(Box::new(g)),
                Err(e) => why.push(e),
            }
        }
        if why.is_empty() {
            why.push("no display".into());
        }
        Err(why.join("; "))
    }
    #[cfg(windows)]
    {
        let _ = monitor;
        Ok(Box::new(gdi::Gdi))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = monitor;
        Err("screen capture is not supported on this system".into())
    }
}

// ------------------------------------------------------------ test picture

struct TestPicture {
    t: f32,
}

impl Grabber for TestPicture {
    fn grab(&mut self) -> Result<Shot, String> {
        let (w, h) = (1280usize, 720usize);
        self.t += 1.0;
        let mut bgra = vec![0u8; w * h * 4];
        let bx = ((self.t * 9.0) as usize) % (w - 200);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let in_box = x >= bx && x < bx + 200 && y >= 260 && y < 460;
                let (r, g, b) = if in_box {
                    (0x35, 0x84, 0xe4)
                } else if (x / 40 + y / 40) % 2 == 0 {
                    (240, 240, 240)
                } else {
                    (40, 40, 48)
                };
                bgra[i] = b;
                bgra[i + 1] = g;
                bgra[i + 2] = r;
                bgra[i + 3] = 255;
            }
        }
        Ok(Shot { w, h, bgra })
    }
}

// ------------------------------------------------------------ X11

#[cfg(target_os = "linux")]
mod x11 {
    use super::{Grabber, Shot};
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat};

    pub struct X11 {
        conn: x11rb::rust_connection::RustConnection,
        root: u32,
        rect: (i16, i16, u16, u16),
    }

    impl X11 {
        pub fn new(monitor: usize) -> Result<Self, String> {
            let (conn, n) = x11rb::connect(None).map_err(|e| format!("X11: {e}"))?;
            let screen = &conn.setup().roots[n];
            let root = screen.root;
            let mut rect = (0, 0, screen.width_in_pixels, screen.height_in_pixels);
            if let Ok(Ok(r)) = conn.randr_get_monitors(root, true).map(|c| c.reply()) {
                let mut mons = r.monitors;
                mons.sort_by_key(|m| (!m.primary, m.x, m.y));
                if let Some(m) = mons.get(monitor).or(mons.first()) {
                    rect = (m.x, m.y, m.width, m.height);
                }
            }
            Ok(Self { conn, root, rect })
        }
    }

    impl Grabber for X11 {
        fn grab(&mut self) -> Result<Shot, String> {
            let (x, y, w, h) = self.rect;
            let img = self.conn.get_image(ImageFormat::Z_PIXMAP, self.root, x, y, w, h, !0).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
            let (w, h) = (w as usize, h as usize);
            if img.data.len() < w * h * 4 {
                return Err(format!("X11: unexpected image ({} bytes, depth {})", img.data.len(), img.depth));
            }
            let mut bgra = img.data;
            bgra.truncate(w * h * 4);
            Ok(Shot { w, h, bgra })
        }
    }
}

// ------------------------------------------------------------ Wayland (wlroots)

#[cfg(target_os = "linux")]
mod wlr {
    use super::{Grabber, Shot};
    use std::os::fd::{AsFd, FromRawFd};
    use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
    use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as mgr};

    #[derive(Default)]
    struct State {
        shm: Option<wl_shm::WlShm>,
        mgr: Option<mgr::ZwlrScreencopyManagerV1>,
        outputs: Vec<wl_output::WlOutput>,
        fmt: Option<(wl_shm::Format, u32, u32, u32)>,
        y_invert: bool,
        ready: bool,
        failed: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for State {
        fn event(st: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = ev {
                match interface.as_str() {
                    "wl_shm" => st.shm = Some(reg.bind(name, 1, qh, ())),
                    "zwlr_screencopy_manager_v1" => st.mgr = Some(reg.bind(name, version.min(3), qh, ())),
                    "wl_output" => st.outputs.push(reg.bind(name, version.min(2), qh, ())),
                    _ => {}
                }
            }
        }
    }

    macro_rules! ignore {
        ($t:ty) => {
            impl Dispatch<$t, ()> for State {
                fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
            }
        };
    }
    ignore!(wl_shm::WlShm);
    ignore!(wl_output::WlOutput);
    ignore!(wl_shm_pool::WlShmPool);
    ignore!(wl_buffer::WlBuffer);
    ignore!(mgr::ZwlrScreencopyManagerV1);

    impl Dispatch<frame::ZwlrScreencopyFrameV1, ()> for State {
        fn event(st: &mut Self, _: &frame::ZwlrScreencopyFrameV1, ev: frame::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            match ev {
                frame::Event::Buffer { format: WEnum::Value(f), width, height, stride } => {
                    let good = matches!(f, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 | wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888);
                    if good && st.fmt.is_none() {
                        st.fmt = Some((f, width, height, stride));
                    }
                }
                frame::Event::Flags { flags: WEnum::Value(fl) } => st.y_invert = fl.contains(frame::Flags::YInvert),
                frame::Event::Ready { .. } => st.ready = true,
                frame::Event::Failed => st.failed = true,
                _ => {}
            }
        }
    }

    pub struct Wlr {
        _conn: Connection,
        queue: EventQueue<State>,
        st: State,
        output: wl_output::WlOutput,
        mem: Option<(memmap2::MmapMut, std::fs::File, wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, (wl_shm::Format, u32, u32, u32))>,
    }

    impl Wlr {
        pub fn new(monitor: usize) -> Result<Self, String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("Wayland: {e}"))?;
            let mut queue = conn.new_event_queue();
            let qh = queue.handle();
            conn.display().get_registry(&qh, ());
            let mut st = State::default();
            queue.roundtrip(&mut st).map_err(|e| e.to_string())?;
            if st.mgr.is_none() {
                return Err("Wayland: this desktop has no wlr-screencopy (GNOME/KDE use the portal)".into());
            }
            if st.shm.is_none() || st.outputs.is_empty() {
                return Err("Wayland: no shared memory or no monitor".into());
            }
            let output = st.outputs.get(monitor).unwrap_or(&st.outputs[0]).clone();
            Ok(Self { _conn: conn, queue, st, output, mem: None })
        }
    }

    impl Grabber for Wlr {
        fn grab(&mut self) -> Result<Shot, String> {
            let qh = self.queue.handle();
            self.st.fmt = None;
            self.st.ready = false;
            self.st.failed = false;
            self.st.y_invert = false;
            let fr = self.st.mgr.as_ref().unwrap().capture_output(1, &self.output, &qh, ());
            // the compositor tells the buffer format first
            let t0 = std::time::Instant::now();
            while self.st.fmt.is_none() && !self.st.failed {
                self.queue.roundtrip(&mut self.st).map_err(|e| e.to_string())?;
                if t0.elapsed().as_secs() > 2 {
                    fr.destroy();
                    return Err("Wayland: no buffer format".into());
                }
            }
            let Some(fmt) = self.st.fmt else {
                fr.destroy();
                return Err("Wayland: capture refused".into());
            };
            let (f, w, h, stride) = fmt;
            let size = (stride * h) as usize;
            if self.mem.as_ref().map(|m| m.4 != fmt).unwrap_or(true) {
                if let Some((_, _, pool, buf, _)) = self.mem.take() {
                    buf.destroy();
                    pool.destroy();
                }
                let fd = unsafe { libc::memfd_create(c"cybercord-screen".as_ptr(), libc::MFD_CLOEXEC) };
                if fd < 0 {
                    return Err("memfd failed".into());
                }
                let file = unsafe { std::fs::File::from_raw_fd(fd) };
                file.set_len(size as u64).map_err(|e| e.to_string())?;
                let map = unsafe { memmap2::MmapMut::map_mut(&file) }.map_err(|e| e.to_string())?;
                let shm = self.st.shm.as_ref().unwrap();
                let pool = shm.create_pool(file.as_fd(), size as i32, &qh, ());
                let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, f, &qh, ());
                self.mem = Some((map, file, pool, buf, fmt));
            }
            let (map, _, _, buf, _) = self.mem.as_ref().unwrap();
            fr.copy(buf);
            let t0 = std::time::Instant::now();
            while !self.st.ready && !self.st.failed {
                self.queue.blocking_dispatch(&mut self.st).map_err(|e| e.to_string())?;
                if t0.elapsed().as_secs() > 2 {
                    break;
                }
            }
            fr.destroy();
            if !self.st.ready {
                return Err("Wayland: copy failed".into());
            }
            let (w, h, stride) = (w as usize, h as usize, stride as usize);
            let swap = matches!(f, wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888);
            let mut bgra = vec![0u8; w * h * 4];
            for y in 0..h {
                let sy = if self.st.y_invert { h - 1 - y } else { y };
                let src = &map[sy * stride..sy * stride + w * 4];
                let dst = &mut bgra[y * w * 4..(y + 1) * w * 4];
                dst.copy_from_slice(src);
                if swap {
                    for px in dst.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                }
            }
            Ok(Shot { w, h, bgra })
        }
    }
}

// ------------------------------------------------------------ Wayland (GNOME, KDE): portal

#[cfg(target_os = "linux")]
mod portal {
    use super::{Grabber, Shot};
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    /// The desktop portal's screenshot: a file per picture, so a few frames
    /// a second at best — but it works where nothing else is allowed.
    pub struct Portal {
        conn: zbus::blocking::Connection,
        n: u32,
    }

    impl Portal {
        pub fn new() -> Result<Self, String> {
            let conn = zbus::blocking::Connection::session().map_err(|e| format!("portal: {e}"))?;
            let mut p = Self { conn, n: 0 };
            // one picture now: fails early (and asks for permission once)
            p.grab()?;
            Ok(p)
        }
    }

    impl Grabber for Portal {
        fn grab(&mut self) -> Result<Shot, String> {
            self.n += 1;
            let token = format!("cybercord{}_{}", std::process::id(), self.n);
            let sender = self.conn.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
            let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
            let req = zbus::blocking::Proxy::new(&self.conn, "org.freedesktop.portal.Desktop", path.as_str(), "org.freedesktop.portal.Request").map_err(|e| e.to_string())?;
            let mut signals = req.receive_signal("Response").map_err(|e| e.to_string())?;
            let mut opts: HashMap<&str, Value> = HashMap::new();
            opts.insert("handle_token", Value::from(token.as_str()));
            opts.insert("interactive", Value::from(false));
            let shot = zbus::blocking::Proxy::new(&self.conn, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Screenshot").map_err(|e| e.to_string())?;
            let _: OwnedObjectPath = shot.call("Screenshot", &("", opts)).map_err(|e| format!("portal: {e}"))?;
            let msg = signals.next().ok_or("portal: no answer")?;
            let (code, res): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(|e| e.to_string())?;
            if code != 0 {
                return Err("portal: screenshot refused".into());
            }
            let uri: String = res.get("uri").and_then(|v| <&str>::try_from(v).ok()).map(|s| s.to_string()).ok_or("portal: no file")?;
            let file = uri.trim_start_matches("file://");
            let file = percent_decode(file);
            let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&file);
            let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgba8();
            let (w, h) = (img.width() as usize, img.height() as usize);
            let mut bgra = img.into_raw();
            for px in bgra.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            Ok(Shot { w, h, bgra })
        }
    }

    fn percent_decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

// ------------------------------------------------------------ Windows (GDI)

#[cfg(windows)]
mod gdi {
    use super::{Grabber, Shot};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    pub struct Gdi;

    impl Grabber for Gdi {
        fn grab(&mut self) -> Result<Shot, String> {
            unsafe {
                let w = GetSystemMetrics(SM_CXSCREEN);
                let h = GetSystemMetrics(SM_CYSCREEN);
                if w <= 0 || h <= 0 {
                    return Err("no screen".into());
                }
                let screen = GetDC(std::ptr::null_mut());
                let mem = CreateCompatibleDC(screen);
                let bmp = CreateCompatibleBitmap(screen, w, h);
                let old = SelectObject(mem, bmp);
                let ok = BitBlt(mem, 0, 0, w, h, screen, 0, 0, SRCCOPY | CAPTUREBLT);
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = w;
                bi.bmiHeader.biHeight = -h; // top-down
                bi.bmiHeader.biPlanes = 1;
                bi.bmiHeader.biBitCount = 32;
                bi.bmiHeader.biCompression = BI_RGB;
                let mut bgra = vec![0u8; (w * h * 4) as usize];
                let lines = GetDIBits(mem, bmp, 0, h as u32, bgra.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
                ReleaseDC(std::ptr::null_mut(), screen);
                if ok == 0 || lines == 0 {
                    return Err("screen capture failed".into());
                }
                Ok(Shot { w: w as usize, h: h as usize, bgra })
            }
        }
    }
}

// ------------------------------------------------------------ scaling

/// Fit into `max_w` (keeping the shape), even sizes for the video encoder.
pub fn fit(s: &Shot, max_w: usize) -> Shot {
    let mut cur: Option<Shot> = None;
    // halve with a 2×2 average while far too big (keeps text readable)
    loop {
        let src = cur.as_ref().unwrap_or(s);
        if src.w < max_w * 2 {
            break;
        }
        let (w, h) = (src.w / 2, src.h / 2);
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let a = ((2 * y) * src.w + 2 * x) * 4;
                let b = a + src.w * 4;
                for c in 0..3 {
                    let v = src.bgra[a + c] as u32 + src.bgra[a + 4 + c] as u32 + src.bgra[b + c] as u32 + src.bgra[b + 4 + c] as u32;
                    out[(y * w + x) * 4 + c] = (v / 4) as u8;
                }
            }
        }
        cur = Some(Shot { w, h, bgra: out });
    }
    let src = cur.as_ref().unwrap_or(s);
    let scale = (max_w as f32 / src.w as f32).min(1.0);
    let w = (((src.w as f32 * scale) as usize) & !1).max(2);
    let h = (((src.h as f32 * scale) as usize) & !1).max(2);
    if w == src.w && h == src.h {
        return match cur {
            Some(c) => c,
            None => Shot { w, h, bgra: s.bgra.clone() },
        };
    }
    // bilinear
    let mut out = vec![0u8; w * h * 4];
    let sx = src.w as f32 / w as f32;
    let sy = src.h as f32 / h as f32;
    for y in 0..h {
        let fy = ((y as f32 + 0.5) * sy - 0.5).max(0.0);
        let y0 = (fy as usize).min(src.h - 1);
        let y1 = (y0 + 1).min(src.h - 1);
        let ty = fy - y0 as f32;
        for x in 0..w {
            let fx = ((x as f32 + 0.5) * sx - 0.5).max(0.0);
            let x0 = (fx as usize).min(src.w - 1);
            let x1 = (x0 + 1).min(src.w - 1);
            let tx = fx - x0 as f32;
            for c in 0..3 {
                let p = |xx: usize, yy: usize| src.bgra[(yy * src.w + xx) * 4 + c] as f32;
                let top = p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx;
                let bot = p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx;
                out[(y * w + x) * 4 + c] = (top * (1.0 - ty) + bot * ty) as u8;
            }
        }
    }
    Shot { w, h, bgra: out }
}

// ------------------------------------------------------------ sharing

/// A running screen share. Dropping it stops the capture.
pub struct Sharer {
    stop: Arc<AtomicBool>,
    key: Arc<AtomicBool>,
    pub size: Arc<Mutex<(u16, u16)>>,
}

impl Sharer {
    /// Start capturing; encoded pieces go to `out`. Fails right away when
    /// this system can't capture (the reason is for the person).
    pub fn start(q: Quality, monitor: usize, out: tokio::sync::mpsc::UnboundedSender<Encoded>) -> Result<Sharer, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let key = Arc::new(AtomicBool::new(true));
        let size = Arc::new(Mutex::new((0u16, 0u16)));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let (s2, k2, z2) = (stop.clone(), key.clone(), size.clone());
        std::thread::Builder::new()
            .name("screen-share".into())
            .spawn(move || {
                let mut grab = match open(monitor) {
                    Ok(g) => {
                        let _ = ready_tx.send(Ok(()));
                        g
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                run(&mut *grab, q, &s2, &k2, &z2, &out);
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => Ok(Sharer { stop, key, size }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err("screen capture did not start".into())
            }
        }
    }

    /// Send a full picture next (someone started watching / lost pieces).
    pub fn force_key(&self) {
        self.key.store(true, Ordering::Relaxed);
    }
}

impl Drop for Sharer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(grab: &mut dyn Grabber, q: Quality, stop: &AtomicBool, key: &AtomicBool, size: &Mutex<(u16, u16)>, out: &tokio::sync::mpsc::UnboundedSender<Encoded>) {
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode, UsageType};
    use openh264::formats::{BgraSliceU8, YUVBuffer};
    let (max_w, fps, bps) = q.params();
    let period = Duration::from_millis(1000 / fps as u64);
    let mut enc: Option<(Encoder, usize, usize)> = None;
    let mut seq = 0u32;
    let mut fails = 0;
    while !stop.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        let shot = match grab.grab() {
            Ok(s) => {
                fails = 0;
                s
            }
            Err(e) => {
                fails += 1;
                tracing::warn!("screen capture: {e}");
                if fails > 20 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(300));
                continue;
            }
        };
        let s = fit(&shot, max_w);
        drop(shot);
        if enc.as_ref().map(|e| (e.1, e.2) != (s.w, s.h)).unwrap_or(true) {
            let cfg = EncoderConfig::new()
                .bitrate(BitRate::from_bps(bps))
                .max_frame_rate(FrameRate::from_hz(fps as f32))
                .usage_type(UsageType::ScreenContentRealTime)
                .rate_control_mode(RateControlMode::Bitrate)
                .skip_frames(true)
                .intra_frame_period(IntraFramePeriod::from_num_frames(fps * 4));
            match Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg) {
                Ok(e) => enc = Some((e, s.w, s.h)),
                Err(e) => {
                    tracing::warn!("screen encoder: {e}");
                    return;
                }
            }
            *size.lock().unwrap() = (s.w as u16, s.h as u16);
            key.store(true, Ordering::Relaxed);
        }
        let (e, w, h) = enc.as_mut().unwrap();
        if key.swap(false, Ordering::Relaxed) {
            e.force_intra_frame();
        }
        let yuv = YUVBuffer::from_bgra8_source(BgraSliceU8::new(&s.bgra, (*w, *h)));
        match e.encode(&yuv) {
            Ok(bs) => {
                let ft = bs.frame_type();
                if !matches!(ft, FrameType::Skip | FrameType::Invalid) {
                    let data = bs.to_vec();
                    if !data.is_empty() {
                        let k = matches!(ft, FrameType::IDR | FrameType::I);
                        if out.send(Encoded { seq, key: k, w: *w as u16, h: *h as u16, data }).is_err() {
                            return;
                        }
                        seq = seq.wrapping_add(1);
                    }
                }
            }
            Err(err) => tracing::warn!("screen encode: {err}"),
        }
        let spent = t0.elapsed();
        if spent < period {
            std::thread::sleep(period - spent);
        }
    }
}

// ------------------------------------------------------------ watching

/// The newest decoded picture of a stream (RGBA).
pub struct Picture {
    pub version: u32,
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Decodes one person's stream on its own thread; the window shows `latest`.
pub struct Viewer {
    tx: std::sync::mpsc::Sender<(bool, Vec<u8>)>,
    pub latest: Arc<Mutex<Option<Picture>>>,
    /// The picture broke (lost pieces): ask the sharer for a full one.
    pub need_key: Arc<AtomicBool>,
    pub frames: Arc<AtomicU32>,
}

impl Viewer {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<(bool, Vec<u8>)>();
        let latest: Arc<Mutex<Option<Picture>>> = Arc::new(Mutex::new(None));
        let need_key = Arc::new(AtomicBool::new(true));
        let frames = Arc::new(AtomicU32::new(0));
        let (l2, n2, f2) = (latest.clone(), need_key.clone(), frames.clone());
        let _ = std::thread::Builder::new().name("screen-view".into()).spawn(move || {
            use openh264::decoder::Decoder;
            use openh264::formats::YUVSource;
            let Ok(mut dec) = Decoder::new() else { return };
            let mut version = 0u32;
            while let Ok((key, data)) = rx.recv() {
                // after a loss only a full picture can be shown again
                if n2.load(Ordering::Relaxed) && !key {
                    continue;
                }
                match dec.decode(&data) {
                    Ok(Some(img)) => {
                        n2.store(false, Ordering::Relaxed);
                        let (w, h) = img.dimensions();
                        let mut rgba = vec![0u8; w * h * 4];
                        img.write_rgba8(&mut rgba);
                        version = version.wrapping_add(1);
                        f2.fetch_add(1, Ordering::Relaxed);
                        *l2.lock().unwrap() = Some(Picture { version, w, h, rgba });
                    }
                    Ok(None) => {}
                    Err(_) => {
                        n2.store(true, Ordering::Relaxed);
                        if let Ok(d) = Decoder::new() {
                            dec = d;
                        }
                    }
                }
            }
        });
        Self { tx, latest, need_key, frames }
    }

    /// A piece arrived. `gap`: pieces were lost before it.
    pub fn push(&self, key: bool, gap: bool, data: Vec<u8>) {
        if gap && !key {
            self.need_key.store(true, Ordering::Relaxed);
        }
        let _ = self.tx.send((key, data));
    }
}

impl Default for Viewer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real display: `DISPLAY=:0 cargo test -- --ignored real_capture`.
    #[test]
    #[ignore]
    fn real_capture() {
        let mut g = open(0).expect("capture");
        let s = g.grab().expect("picture");
        assert!(s.w > 100 && s.h > 100 && s.bgra.len() == s.w * s.h * 4);
        assert!(s.bgra.chunks_exact(4).any(|p| p[0] != 0 || p[1] != 0 || p[2] != 0), "not all black");
        eprintln!("captured {}x{}", s.w, s.h);
    }

    #[test]
    fn fit_keeps_shape_and_even_sizes() {
        let s = Shot { w: 2561, h: 1441, bgra: vec![128; 2561 * 1441 * 4] };
        let f = fit(&s, 1280);
        assert!(f.w <= 1280 && f.w % 2 == 0 && f.h % 2 == 0);
        assert!((f.w as f32 / f.h as f32 - 2561.0 / 1441.0).abs() < 0.02);
        assert_eq!(f.bgra.len(), f.w * f.h * 4);
        assert!(f.bgra[0] == 128);
    }

    #[test]
    fn encode_then_decode_the_test_picture() {
        std::env::set_var("CYBERCORD_TEST_SCREEN", "1");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sharer = Sharer::start(Quality::Smooth, 0, tx).expect("test picture");
        let viewer = Viewer::new();
        let t0 = Instant::now();
        let mut bytes = 0usize;
        let mut n = 0;
        let mut first_key = None;
        while t0.elapsed() < Duration::from_secs(4) && n < 20 {
            if let Ok(e) = rx.try_recv() {
                if first_key.is_none() {
                    first_key = Some(e.key);
                }
                bytes += e.data.len();
                n += 1;
                viewer.push(e.key, false, e.data);
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        drop(sharer);
        assert_eq!(first_key, Some(true), "the stream starts with a full picture");
        assert!(n >= 10, "frames: {n}");
        std::thread::sleep(Duration::from_millis(300));
        let pic = viewer.latest.lock().unwrap();
        let pic = pic.as_ref().expect("decoded");
        assert_eq!((pic.w, pic.h), (1280, 720));
        // the checkerboard survives: a light square at the top-left corner
        let px = &pic.rgba[(10 * pic.w + 10) * 4..(10 * pic.w + 10) * 4 + 3];
        assert!(px.iter().all(|v| *v > 180), "{px:?}");
        // and it's small enough for a home connection (≈ 1.4 Mbit/s)
        assert!(bytes / n < 120_000, "average piece {} bytes", bytes / n);
    }
}
