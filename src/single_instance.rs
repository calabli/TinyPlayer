//! Single-instance support: opening a file while TinyPlayer is already
//! running hands it to the existing window instead of starting another.
//! With the "several windows" setting on, it starts a window of its own
//! instead: another process, independent of the first except for the shared
//! library and settings (see [`is_extra`]).
//!
//! The first instance listens on a loopback TCP port; later instances
//! connect, send their file list, and exit. The port is derived from the
//! data directory, so instances with a different `TINYPLAYER_DATA_DIR`
//! (tests, portable copies) don't talk to each other.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

const MAGIC: &str = "TINYPLAYER/1\n";

/// This process is a further window beside one that's already running.
static EXTRA: AtomicBool = AtomicBool::new(false);

/// Whether this is a further window. It leaves what must happen once per
/// session to the first one: the clean-up and the update check at start, the
/// library scan, the window's saved place and the clear-on-exit.
pub fn is_extra() -> bool {
    EXTRA.load(Ordering::Relaxed)
}

/// Added to the names of work folders, so windows don't share one and mix up
/// each other's frames.
pub fn work_tag() -> String {
    if is_extra() { format!("-{}", std::process::id()) } else { String::new() }
}

fn port() -> u16 {
    // Fixed FNV-1a hash so the port stays stable across Rust versions.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in crate::history::data_dir().to_string_lossy().to_lowercase().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    // Stay in the dynamic/private range.
    49_200 + (h % 10_000) as u16
}

fn addr() -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port())
}

pub enum Role {
    /// We're the running instance. The listener is None if the port was
    /// taken by something else; we then just run without single-instance.
    Primary(Option<TcpListener>),
    /// Another instance took our files; this process should exit.
    Forwarded,
    /// Another instance runs, and this process is a window of its own.
    Extra,
}

/// `several` is the "several windows" setting: files aren't handed to a
/// running instance then.
pub fn acquire(files: &[String], several: bool) -> Role {
    // Try to become the primary instance first: binding is instant, whereas
    // connecting to a port nobody listens on can stall on Windows until the
    // timeout (this used to add ~300 ms to every cold start).
    if let Ok(listener) = TcpListener::bind(addr()) {
        return Role::Primary(Some(listener));
    }
    if several {
        EXTRA.store(true, Ordering::Relaxed);
        return Role::Extra;
    }
    // The port is taken — most likely by a running TinyPlayer.
    if let Ok(mut s) = TcpStream::connect_timeout(&addr().into(), Duration::from_millis(500)) {
        let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
        let mut msg = String::from(MAGIC);
        for f in files {
            msg.push_str(&from_anywhere(f));
            msg.push('\n');
        }
        if s.write_all(msg.as_bytes()).is_ok() {
            // Signal end of request so the server responds immediately without
            // waiting for its read timeout.
            let _ = s.shutdown(Shutdown::Write);
            // Wait for the ack so we only exit once the files were taken.
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut ack = [0u8; 2];
            if s.read_exact(&mut ack).is_ok() && &ack == b"OK" {
                return Role::Forwarded;
            }
        }
    }
    // Something else holds the port (or the other instance didn't answer):
    // run normally, just without single-instance support.
    Role::Primary(None)
}

/// `file` as another process finds it, which has its own current folder. A
/// web address is the same everywhere.
fn from_anywhere(file: &str) -> String {
    if file.contains("://") {
        return file.to_string();
    }
    std::path::absolute(file).map_or_else(|_| file.to_string(), |p| p.to_string_lossy().into_owned())
}

/// Starts another TinyPlayer window, with `files` if any. The new process
/// reads the same setting and so becomes a window of its own.
pub fn open_new_window(files: &[String]) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(exe);
    for f in files {
        cmd.arg(from_anywhere(f));
    }
    let spawned = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match spawned {
        // Collected when it ends, so it doesn't linger as a zombie.
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("new window: {e}"),
    }
}

/// Accepts file lists from later instances on a background thread and sends
/// each list (empty = "just bring the window forward") to `tx`, then calls `wake`.
pub fn serve(listener: TcpListener, tx: Sender<Vec<String>>, wake: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || accept(&listener, &tx, &wake))
        .ok();
}

/// For a window that doesn't hold the port: takes it over once it's free, so
/// launches still reach a running window after the first one has closed.
/// Without this, nobody listens then, and with "several windows" off a
/// double-clicked file would start a window of its own anyway.
pub fn serve_when_free(tx: Sender<Vec<String>>, wake: impl Fn() + Send + 'static) {
    take_over(addr(), TAKE_OVER_EVERY, tx, wake);
}

const TAKE_OVER_EVERY: Duration = Duration::from_secs(2);

fn take_over(at: SocketAddrV4, every: Duration, tx: Sender<Vec<String>>, wake: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || loop {
            if let Ok(listener) = TcpListener::bind(at) {
                accept(&listener, &tx, &wake);
                return;
            }
            std::thread::sleep(every);
        })
        .ok();
}

/// Returns when the window's receiver is gone.
fn accept(listener: &TcpListener, tx: &Sender<Vec<String>>, wake: &dyn Fn()) {
    for stream in listener.incoming().flatten() {
        let mut s = stream;
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        // Read until the sender pauses (it doesn't close before our ack).
        loop {
            match s.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 1 << 20 {
                        break;
                    }
                    let _ = s.set_read_timeout(Some(Duration::from_millis(150)));
                }
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&buf);
        let Some(body) = text.strip_prefix(MAGIC) else { continue };
        let files: Vec<String> = body.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect();
        let _ = s.write_all(b"OK");
        if tx.send(files).is_err() {
            return;
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_handed_over_as_they_are_and_files_with_their_folder() {
        assert_eq!(from_anywhere("https://example.com/a.mp4?t=1"), "https://example.com/a.mp4?t=1");
        assert_eq!(from_anywhere("rtsp://camera/live"), "rtsp://camera/live");
        let here = std::env::current_dir().unwrap().join("a.mp4");
        assert_eq!(from_anywhere("a.mp4"), here.to_string_lossy());
    }

    #[test]
    fn a_window_takes_the_port_over_once_the_first_one_lets_go() {
        let first = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(at) = first.local_addr().unwrap() else { unreachable!() };
        let (tx, rx) = std::sync::mpsc::channel();
        take_over(at, Duration::from_millis(20), tx, || {});
        std::thread::sleep(Duration::from_millis(60));
        // The first window closes; a later launch then reaches this one.
        drop(first);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut s = loop {
            if let Ok(s) = TcpStream::connect(at) {
                break s;
            }
            assert!(std::time::Instant::now() < deadline, "nobody took the port over");
            std::thread::sleep(Duration::from_millis(20));
        };
        s.write_all(format!("{MAGIC}/videos/a.mp4\n").as_bytes()).unwrap();
        s.shutdown(Shutdown::Write).unwrap();
        let mut ack = [0u8; 2];
        s.read_exact(&mut ack).unwrap();
        assert_eq!(&ack, b"OK");
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), ["/videos/a.mp4"]);
    }
}
