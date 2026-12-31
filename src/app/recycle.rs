//! Deleting the playing video into the recycle bin, and the prompt that
//! takes it back.

use std::path::Path;
use std::sync::mpsc;

use super::*;
use crate::library::Library;
use crate::library::trash::{Entry, bin_source, verify_source};

/// How long "Undo" stays on screen.
const UNDO_SECS: f64 = 5.0;
/// A Windows player lets go of the file a moment after it moves on, so the
/// move is tried this many times, 100 ms apart.
const MOVE_TRIES: u32 = 30;

struct Done {
    result: Result<Entry, String>,
    path: String,
    playback: Playback,
    /// Where it was in the playlist, and the playlist's generation once
    /// it was taken out: a failed move puts it back only into that list.
    index: Option<usize>,
    generation: u64,
    /// Which queue it was in, however that was edited since.
    queue: u64,
}

struct Playback {
    position: f64,
    paused: bool,
}

struct Undo {
    entry: Entry,
    index: Option<usize>,
    generation: u64,
    /// Which queue it was in, however that was edited since.
    queue: u64,
    playback: Playback,
    at: f64,
}

struct Restored {
    undo: Undo,
    result: std::io::Result<std::path::PathBuf>,
    current: Option<playlist::EntryId>,
}

pub(super) struct Bin {
    workers: Vec<std::thread::JoinHandle<()>>,
    restoring: Option<mpsc::Receiver<Restored>>,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    /// The latest video moved in, its place in the playlist, and when.
    undo: Option<Undo>,
}

impl Default for Bin {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { workers: Vec::new(), tx, rx, undo: None, restoring: None }
    }
}

impl Bin {
    pub(super) fn finish(&mut self) {
        for handle in self.workers.drain(..) {
            if handle.join().is_err() {
                eprintln!("Recycle worker stopped unexpectedly");
            }
        }
    }
}

impl App {
    /// Moves on to the next video, then moves this one into the recycle bin
    /// on a thread of its own: the player has to let go of the file first.
    pub(super) fn bin_playing(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        let path = player.state.path.clone();
        if player.state.idle || !crate::library_ui::is_local_file(&path) {
            return;
        }
        // Opening a new file is asynchronous. Repeated Delete events must
        // never remove a different row while mpv still reports the old file.
        if self.playlist.current.and_then(|i| self.playlist.items.get(i)).is_some_and(|item| item.path != path) {
            return;
        }
        let source = match bin_source(Path::new(&path)) {
            Ok(source) => source,
            Err(err) => {
                self.show_osd(ctx, tf("Couldn't move it to the recycle bin: {}", &[&err.to_string()]));
                return;
            }
        };
        let duration = player.state.duration;
        let playback = Playback { position: player.state.position, paused: player.state.paused };
        // Its history moves with it, so nothing may still wait to be written.
        self.tracker.finish_now();
        let (index, next) = match self.playlist.remove_current() {
            Some((removed, next)) => (Some(removed), next),
            None => (None, None),
        };
        let generation = self.playlist.generation();
        match next {
            Some(i) => self.play_index(i),
            None => {
                if let Some(p) = &self.player {
                    p.stop();
                }
                self.open_library();
            }
        }
        let queue = self.playlist.queue();
        let tx = self.bin.tx.clone();
        let wake = ctx.clone();
        let db = Library::db_path();
        let original = path.clone();
        let spawned = std::thread::Builder::new().name("move-to-bin".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                move_with_retries(&db, &path, duration, &source)
            }))
            .unwrap_or_else(|_| Err(tr("Recycle bin task failed").to_owned()));
            // A failed move may mean a different file now occupies this path.
            let index =
                index.filter(|_| result.is_ok() || verify_source(Path::new(&path), &source).is_ok());
            let _ = tx.send(Done { result, path, index, generation, queue, playback });
            wake.request_repaint();
        });
        match spawned {
            Ok(handle) => self.bin.workers.push(handle),
            Err(err) => {
                if let Some(i) = index {
                    self.playlist.insert(i, playlist::Item::new(original));
                }
                self.show_osd(ctx, tf("Couldn't move it to the recycle bin: {}", &[&err.to_string()]));
            }
        }
    }

    /// Takes in finished moves: a prompt to undo, or the reason it failed.
    pub(super) fn poll_bin(&mut self, ctx: &egui::Context) {
        let mut i = 0;
        while i < self.bin.workers.len() {
            if self.bin.workers[i].is_finished() {
                if self.bin.workers.swap_remove(i).join().is_err() {
                    self.show_osd(ctx, tr("Recycle bin task failed"));
                }
            } else {
                i += 1;
            }
        }
        if let Some(rx) = &self.bin.restoring {
            match rx.try_recv() {
                Ok(done) => {
                    self.bin.restoring = None;
                    self.finish_undo(ctx, done);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.bin.restoring = None;
                    self.show_osd(ctx, tr("Recycle bin task failed"));
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after_secs(0.1),
            }
        }
        while let Ok(done) = self.bin.rx.try_recv() {
            match done.result {
                Ok(entry) => {
                    let now = ctx.input(|i| i.time);
                    self.bin.undo = Some(Undo {
                        entry,
                        index: done.index,
                        generation: done.generation,
                        queue: done.queue,
                        playback: done.playback,
                        at: now,
                    });
                    self.recent_dirty = true;
                    self.library.mark_dirty();
                }
                Err(err) => {
                    // It's still there: back into the list, not playing.
                    if let Some(i) = done.index
                        && self.playlist.generation() == done.generation
                    {
                        self.playlist.insert(i, playlist::Item::new(done.path));
                    }
                    self.show_osd(ctx, tf("Couldn't move it to the recycle bin: {}", &[&err]));
                }
            }
        }
    }

    fn undo_bin(&mut self, ctx: &egui::Context) {
        if self.bin.restoring.is_some() {
            return;
        }
        let Some(undo) = self.bin.undo.take() else { return };
        let current = self.playlist.current.map(|i| self.playlist.items[i].id);
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new().name("bin-undo".into()).spawn(move || {
            let result = Library::open(&Library::db_path())
                .map_err(std::io::Error::other)
                .and_then(|lib| lib.restore_from_bin(undo.entry.id));
            let _ = tx.send(Restored { undo, result, current });
            wake.request_repaint();
        });
        match spawned {
            Ok(handle) => {
                self.bin.workers.push(handle);
                self.bin.restoring = Some(rx);
            }
            Err(err) => self.show_osd(ctx, tf("Couldn't restore it: {}", &[&err.to_string()])),
        }
    }

    fn finish_undo(&mut self, ctx: &egui::Context, done: Restored) {
        let Undo { index, generation, queue, playback, .. } = done.undo;
        let restored = done.result;
        match restored {
            Ok(path) => {
                self.library.mark_dirty();
                self.recent_dirty = true;
                let path = path.to_string_lossy().into_owned();
                let index = index.unwrap_or(usize::MAX);
                let same_current = done.current == self.playlist.current.map(|i| self.playlist.items[i].id);
                let restored =
                    if same_current { self.playlist.restore_item(generation, index, path.clone()) } else { None };
                let Some(i) = restored else {
                    // The viewer has moved on: say so, and leave playback alone.
                    if self.playlist.queue() == queue {
                        self.playlist.insert(index, playlist::Item::new(path));
                        self.show_osd(ctx, tr("Restored to the playlist"));
                    } else {
                        self.show_osd(ctx, tr("Restored to its folder"));
                    }
                    return;
                };
                let Playback { position, paused } = playback;
                self.next_start = Some(NextStart::new(
                    self.playlist.items[i].path.clone(),
                    StartFrom::TakeOver { position, paused },
                ));
                self.show_library = false;
                self.play_index(i);
            }
            Err(err) => self.show_osd(ctx, tf("Couldn't restore it: {}", &[&err.to_string()])),
        }
    }

    /// "Moved to the recycle bin · Undo", near the bottom of the window,
    /// over the player or the library.
    pub(super) fn draw_bin_undo(&mut self, ctx: &egui::Context, full: Rect) {
        if self.bin.restoring.is_some() {
            return;
        }
        let Some(Undo { entry, at, .. }) = &self.bin.undo else { return };
        let now = ctx.input(|i| i.time);
        let age = now - at;
        if age >= UNDO_SECS {
            self.bin.undo = None;
            return;
        }
        ctx.request_repaint_after_secs(0.1);
        let alpha = ((UNDO_SECS - age) / 0.25).min(1.0) as f32;
        let a = |c: Color32| c.gamma_multiply(alpha);
        let text = tr("Moved to the recycle bin");
        let detail = format!("{} · {}", entry.name(), crate::recycle_page::size_text(entry.size));
        let undo_label = tr("Undo");
        let font = FontId::proportional(13.0);
        let small = FontId::proportional(11.5);
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("bin_undo_paint")));
        let tw = p.layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x;
        let detail = elide(&p, &detail, small.clone(), 320.0);
        let dw = p.layout_no_wrap(detail.clone(), small.clone(), TEXT_2).size().x;
        let uw = p.layout_no_wrap(undo_label.to_string(), font.clone(), ACCENT).size().x;
        let w = tw.max(dw) + uw + 52.0;
        let rect = Rect::from_center_size(pos2(full.center().x, full.bottom() - 132.0), vec2(w, 50.0));
        let mut clicked = false;
        egui::Area::new(egui::Id::unique("bin_undo")).order(egui::Order::Foreground).fixed_pos(rect.min).show(
            ctx,
            |ui| {
                let (r, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
                let p = ui.painter();
                p.rect_filled(r, 12.0, theme::glass((230.0 * alpha) as u8));
                p.rect_stroke(
                    r,
                    12.0,
                    Stroke::new(0.5, Color32::from_white_alpha((44.0 * alpha) as u8)),
                    StrokeKind::Inside,
                );
                p.text(pos2(r.left() + 16.0, r.top() + 16.0), Align2::LEFT_CENTER, text, font.clone(), a(TEXT));
                p.text(pos2(r.left() + 16.0, r.top() + 34.0), Align2::LEFT_CENTER, detail, small, a(TEXT_2));
                let link =
                    Rect::from_center_size(pos2(r.right() - 16.0 - uw / 2.0, r.center().y), vec2(uw + 12.0, 28.0));
                let resp = ui.interact(link, egui::Id::unique("bin_undo_link"), Sense::click());
                let color = if resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.3) } else { ACCENT };
                p.text(link.center(), Align2::CENTER_CENTER, undo_label, font, a(color));
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                clicked = resp.clicked();
            },
        );
        if clicked {
            self.undo_bin(ctx);
        }
    }
}

fn move_with_retries(db: &Path, path: &str, duration: f64, source: &same_file::Handle) -> Result<Entry, String> {
    let lib = Library::open(db).map_err(|e| e.to_string())?;
    let mut last = String::new();
    for _ in 0..MOVE_TRIES {
        match lib.move_checked(Path::new(path), duration, source) {
            Ok(entry) => return Ok(entry),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::InvalidInput
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::AlreadyExists
                        | std::io::ErrorKind::Other
                ) =>
            {
                return Err(err.to_string());
            }
            Err(err) => last = err.to_string(),
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(last)
}
