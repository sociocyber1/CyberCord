//! One CyberCord per data folder. Starting it again (from the menu, or because
//! the window seemed gone) used to start a second node: double CPU, double
//! memory, two nodes fighting for the same port. Now the second start asks the
//! first to show its window and exits.
//!
//! A tiny listener on 127.0.0.1 (a port derived from the data folder), nothing
//! leaves the computer.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use eframe::egui;

/// The window's context, once it exists.
pub static CTX: OnceLock<egui::Context> = OnceLock::new();
/// Another start asked us to show the window.
pub static SHOW: AtomicBool = AtomicBool::new(false);

fn addr() -> SocketAddr {
    let dir = cybercord_node::store::data_dir();
    let h = blake3::hash(dir.to_string_lossy().as_bytes());
    let port = 47_600 + (u16::from_le_bytes([h.as_bytes()[0], h.as_bytes()[1]]) % 300);
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// True if another CyberCord with this data folder is running (it was asked
/// to show its window). Otherwise start listening and return false.
pub fn already_running() -> bool {
    let a = addr();
    if let Ok(mut s) = TcpStream::connect_timeout(&a, Duration::from_millis(300)) {
        let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
        if s.write_all(b"cybercord show\n").is_ok() {
            let mut line = String::new();
            if BufReader::new(&s).read_line(&mut line).is_ok() && line.starts_with("cybercord ok") {
                return true;
            }
        }
    }
    if let Ok(l) = TcpListener::bind(a) {
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                for s in l.incoming().flatten() {
                    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
                    let mut line = String::new();
                    let mut r = BufReader::new(&s);
                    if r.read_line(&mut line).is_ok() && line.trim() == "cybercord show" {
                        let _ = (&s).write_all(b"cybercord ok\n");
                        SHOW.store(true, Ordering::SeqCst);
                        if let Some(ctx) = CTX.get() {
                            crate::tray::bring_to_front(ctx);
                        }
                    }
                }
            })
            .ok();
    }
    false
}

/// Called each frame: was the window asked to come back?
pub fn take_show() -> bool {
    SHOW.swap(false, Ordering::SeqCst)
}
