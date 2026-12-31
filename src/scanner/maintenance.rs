//! Recovery gates catalog walks. Expiration and bounded recovery retries
//! run here, independently of playback throttling and slow media folders.
use super::*;

pub(super) fn run(
    requests: Receiver<Cmd>,
    scans: Sender<Cmd>,
    out: Sender<Msg>,
    ctx: egui::Context,
    quit: Arc<AtomicBool>,
    policy: Option<Arc<AtomicU32>>,
) {
    let notify = |message| {
        let _ = out.send(message);
        ctx.request_repaint();
    };
    if policy.is_some() {
        crate::file_move::clear_leftovers();
    }
    let mut attempts = 0usize;
    let mut expire = policy.is_some();
    let mut walk_requested = false;
    let mut recovering = false;
    let mut cleanup_failed = false;
    let mut catalog = None;
    loop {
        let request = match attempts {
            1..=5 => requests.recv_timeout(Duration::from_secs(1 << (attempts - 1))),
            _ => requests.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match request {
            Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Cmd::ScanAll) => {
                walk_requested = true;
                attempts = 0;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if quit.load(Ordering::Relaxed) {
            break;
        }
        let recovered = (|| -> std::io::Result<library::trash::Recovery> {
            if catalog.is_none() {
                catalog = open_catalog(&quit).map_err(std::io::Error::other)?;
            }
            catalog.as_ref().ok_or(std::io::ErrorKind::Interrupted)?.recover_operations()
        })();
        let report = match recovered {
            Err(err) => {
                eprintln!("Recovery deferred: {err}");
                attempts += 1;
                notify(Msg::Maintenance { recovery_pending: true, cleanup_failed });
                continue;
            }
            Ok(report) => report,
        };
        if walk_requested || !report.pending && recovering {
            if scans.send(Cmd::ScanAll).is_err() {
                break;
            }
            walk_requested = false;
        }
        recovering = report.pending;
        if expire && let (Some(lib), Some(days)) = (&catalog, &policy) {
            cleanup_failed = match lib.expire_bin(days) {
                Ok((deleted, failed)) => {
                    if deleted != 0 {
                        notify(Msg::Changed);
                    }
                    failed != 0
                }
                Err(err) => {
                    eprintln!("Automatic cleanup deferred: {err}");
                    true
                }
            };
            expire = cleanup_failed;
        }
        notify(Msg::Maintenance { recovery_pending: report.pending, cleanup_failed });
        attempts = if !report.retry && !cleanup_failed { 0 } else { attempts + 1 };
    }
    let _ = scans.send(Cmd::Quit);
}
