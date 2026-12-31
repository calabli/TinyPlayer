//! Opening what the viewer picked or dropped. Folders are listed on a thread
//! of their own, and files that can't be opened are passed over.

use std::sync::mpsc;

use super::*;

/// How long a message about a file that couldn't be opened stays.
const TROUBLE_SECS: f64 = 3.5;
/// After this many files in a row that can't be opened, the rest isn't tried:
/// their disk is probably gone.
const MOST_FAILURES: u32 = 5;

/// What to do with the files once folders are opened up.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    /// Play them instead of the playlist, if nothing was opened since.
    Play { request: u64 },
    /// Play them after the current video, if it's still that playlist.
    After { queue: u64 },
}

struct Listed {
    purpose: Purpose,
    listing: playlist::Listing,
}

pub(super) struct Opening {
    tx: mpsc::Sender<Listed>,
    rx: mpsc::Receiver<Listed>,
    /// Counts what was opened, so a folder listed too late can tell.
    request: u64,
    /// Files that couldn't be opened, in a row.
    failures: u32,
    /// Something was opened with more to go on to. One file that was picked
    /// by itself isn't swapped for another when it can't be opened.
    may_skip: bool,
}

impl Default for Opening {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, request: 0, failures: 0, may_skip: false }
    }
}

impl Opening {
    pub(super) fn loaded(&mut self) {
        self.failures = 0;
        self.may_skip = true;
    }

    /// One more file couldn't be opened. Whether to try the next one, in a
    /// list of `len`.
    fn failed(&mut self, len: usize) -> bool {
        self.failures += 1;
        self.may_skip && self.failures < MOST_FAILURES.min(len as u32)
    }

    fn list(&self, ctx: &egui::Context, paths: Vec<String>, purpose: Purpose) -> std::io::Result<()> {
        let (tx, wake) = (self.tx.clone(), ctx.clone());
        std::thread::Builder::new().name("folder-list".into()).spawn(move || {
            let _ = tx.send(Listed { purpose, listing: playlist::expand(&paths) });
            wake.request_repaint();
        })?;
        Ok(())
    }
}

impl App {
    /// Replaces the queue with whatever was opened or dropped and starts
    /// playing. A single file starts right away; the rest of its folder is
    /// listed in the background and merged in when ready.
    pub(super) fn flush_open(&mut self, ctx: &egui::Context) {
        if !self.multi_drop.is_empty() {
            let files = std::mem::take(&mut self.multi_drop);
            self.drop_into_multi(ctx, files);
        }
        if self.pending_open.is_empty() {
            return;
        }
        self.opening_until = ctx.input(|i| i.time) + OPENING_SECS;
        let paths = std::mem::take(&mut self.pending_open);
        self.opening.request += 1;
        if let [single] = paths.as_slice() && playlist::is_one_file(single) {
            self.play_files(&paths, self.tracker.settings.fill_folder);
            self.fill_from_folder(ctx);
            return;
        }
        let purpose = Purpose::Play { request: self.opening.request };
        self.list_folders(ctx, paths, purpose);
    }

    /// Plays `paths` once the current video ends, folders opened up.
    pub(super) fn open_after_current(&mut self, ctx: &egui::Context, paths: Vec<String>) {
        let purpose = Purpose::After { queue: self.playlist.queue() };
        self.list_folders(ctx, paths, purpose);
    }

    fn list_folders(&mut self, ctx: &egui::Context, paths: Vec<String>, purpose: Purpose) {
        if let Err(err) = self.opening.list(ctx, paths, purpose) {
            eprintln!("Cannot list what was opened: {err}");
            self.show_osd(ctx, tr("Couldn't list folders"));
        }
    }

    /// Queues exactly `paths`, files that are known to be there, and starts the first.
    pub(super) fn play_all(&mut self, paths: &[String]) {
        self.opening.request += 1;
        self.play_files(paths, false);
    }

    fn play_files(&mut self, files: &[String], fill: bool) {
        self.side.metadata.reset();
        let Some(i) = self.playlist.set_files(files, fill) else { return };
        self.opening.failures = 0;
        self.opening.may_skip = self.playlist.len() > 1;
        self.play_index(i);
    }

    fn fill_from_folder(&mut self, ctx: &egui::Context) {
        let Some((generation, dir, name)) = self.playlist.take_pending_fill() else { return };
        let (tx, wake) = (self.fill_tx.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("folder-fill".into()).spawn(move || {
            let files = playlist::scan_dir(&dir);
            let _ = tx.send((generation, name, files));
            wake.request_repaint();
        });
        if let Err(err) = spawned {
            eprintln!("Folder scan could not start: {err}");
            self.show_osd(ctx, tr("Couldn't list folders"));
        }
    }

    /// Takes in what the folders opened or dropped turned out to hold.
    pub(super) fn receive_listed(&mut self, ctx: &egui::Context) {
        while let Ok(Listed { purpose, listing }) = self.opening.rx.try_recv() {
            let stale = match purpose {
                Purpose::Play { request } => request != self.opening.request,
                Purpose::After { queue } => queue != self.playlist.queue(),
            };
            if stale {
                continue;
            }
            if listing.files.is_empty() {
                let text = if listing.unreadable { tr("Couldn't list folders") } else { tr("No videos or music in this folder") };
                self.show_osd(ctx, text);
                continue;
            }
            match purpose {
                Purpose::Play { .. } => self.play_files(&listing.files, false),
                Purpose::After { .. } => {
                    let n = self.playlist.insert_after_current(&listing.files);
                    self.side.scroll_to_current = true;
                    if n == 0 {
                        self.show_osd(ctx, tr("This video is already playing"));
                    } else if self.ended() {
                        // Its end has been and gone, so nothing else would start them.
                        self.on_eof();
                    } else {
                        self.show_osd(ctx, tf("{} added · plays after this video", &[&n]));
                    }
                }
            }
        }
    }

    /// The file asked for couldn't be opened, or broke off: says so, and goes
    /// on to the next one.
    pub(super) fn on_open_failed(&mut self, ctx: &egui::Context, why: &str) {
        let current = self.playlist.current;
        let title = current.and_then(|i| self.playlist.items.get(i)).map(|item| item.title.clone()).unwrap_or_default();
        eprintln!("Couldn't open {title}: {why}");
        self.deferred_eof = None;
        self.opening_until = 0.0;
        let next = if self.opening.failed(self.playlist.len()) {
            self.playlist.next(false).filter(|i| Some(*i) != current)
        } else {
            None
        };
        let text = match next {
            Some(i) => {
                self.play_index(i);
                tf("Couldn't open {}. Going on to the next one", &[&title])
            }
            None => tf("Couldn't open: {}", &[&title]),
        };
        self.osd = Some((text, ctx.input(|i| i.time), TROUBLE_SECS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_that_wont_open_are_passed_over_but_not_forever() {
        let mut opening = Opening::default();
        assert!(!opening.failed(20), "one file, opened by itself");
        opening.loaded();
        let tries = (0..20).take_while(|_| opening.failed(20)).count();
        assert_eq!(tries as u32, MOST_FAILURES - 1);
        // Each one of a short list is tried once.
        opening.loaded();
        assert!(opening.failed(3) && opening.failed(3) && !opening.failed(3));
    }
}
