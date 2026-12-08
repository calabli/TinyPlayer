//! Player events and messages from the background: a file opening, files
//! handed over by Finder or a later launch, and the sleep timer.

use super::*;

impl App {
    /// A new file is open: reset what belonged to the last one, and resume
    /// where it was left (or carry on from a multi-view slot).
    pub(super) fn on_file_loaded(&mut self, now: f64) {
        let Some(player) = &mut self.player else { return };
        self.resume_prompt = None;
        self.current_fav = self.library.is_favorite_path(&player.state.path);
        self.current_size = crate::library_ui::is_local_file(&player.state.path)
            .then(|| std::fs::metadata(&player.state.path).ok().map(|m| m.len()))
            .flatten();
        self.ab = AbLoop::default();
        player.set_ab_loop(self.ab);
        self.view = View::default();
        player.set_view(self.view);
        if self.vr.format.take().is_some() {
            player.set_panorama(false, &self.tracker.settings);
        }
        self.vr.pending = true;
        self.quick.crop = Crop::Off;
        player.set_crop(None);
        let key = crate::history::file_key(&player.state.path);
        let bookmarks = match (&key, &self.tracker.store) {
            (Some(k), Some(st)) => st.bookmarks(k),
            _ => Vec::new(),
        };
        self.marks = Marks { key, chapters: player.chapters(), bookmarks };
        let resume = self.tracker.file_loaded(&player.state);
        let taken = self.take_over.take().filter(|(path, _, _)| *path == player.state.path);
        let start_at = self.start_at.take().filter(|(path, _)| *path == player.state.path);
        if let Some((_, pos, paused)) = taken {
            // Taken over from a multi-view slot: it just carries on.
            player.seek_to(pos, true);
            player.mpv.set_flag("pause", paused);
        } else if let Some((_, at)) = start_at {
            player.seek_to(at, true);
            let msg = tf("From the favorited moment {} · Home to restart", &[&fmt_time(at)]);
            self.osd = Some((msg, now, 3.5));
        } else {
            match resume {
                Resume::Resumed(pos) => {
                    player.seek_to(pos, true);
                    let msg = tf("Resumed at {} · Home to restart", &[&fmt_time(pos)]);
                    self.osd = Some((msg, now, 3.5));
                }
                Resume::Ask(pos) => self.resume_prompt = Some((pos, now)),
                Resume::None => {}
            }
        }
    }

    /// Files from Finder, from later launches (single instance), and folder
    /// scans that fill in the playlist.
    pub(super) fn take_incoming(&mut self, ctx: &egui::Context) {
        let playing = self.player.as_ref().is_some_and(|p| !p.state.idle);
        let opened = crate::mac_open::take();
        if !opened.is_empty() {
            if self.reload_multi_window() && playing {
                // macOS hands a file to the running app instead of starting
                // another. A window that's playing keeps its video; one with
                // nothing open takes the file.
                crate::single_instance::open_new_window(&opened);
            } else {
                self.pending_open.extend(opened);
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
        if let Some(rx) = &self.instance_rx {
            while let Ok(files) = rx.try_recv() {
                self.pending_open.extend(files);
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
        while let Ok((generation, name, files)) = self.fill_rx.try_recv() {
            if self.playlist.merge_folder(generation, &name, files) {
                self.side.scroll_to_current = true;
            }
        }
    }

    /// The sleep timer: warn, pause, or stop at the end of the video.
    pub(super) fn tick_sleep_timer(&mut self, ctx: &egui::Context, eof_edge: bool) {
        let clock = std::time::Instant::now();
        match self.sleep.tick(clock) {
            Some(crate::sleep_timer::Due::Warn) => self.show_osd(ctx, tr("Sleep timer: pausing in 1 minute")),
            Some(crate::sleep_timer::Due::Pause) => {
                if let Some(p) = &self.player {
                    p.mpv.set_flag("pause", true);
                    if self.multi.on {
                        self.multi.pause_all(p);
                    }
                }
                self.show_osd(ctx, tr("Sleep timer: paused"));
            }
            None => {}
        }
        if let Some(left) = self.sleep.left(clock) {
            // Wake up for the warning and the pause even if nothing else repaints.
            let next = if left > 60 { left - 60 } else { left };
            ctx.request_repaint_after_secs(next as f32 + 0.2);
        }
        if eof_edge {
            if self.sleep.video_ended(clock) {
                // Stays on the last frame instead of going on to the next video.
                self.show_osd(ctx, tr("Sleep timer: stopped at the end of the video"));
            } else {
                self.on_eof();
            }
        }
    }
}

impl App {
    /// "Several windows" as last saved by any window. Each window keeps its
    /// own copy of the settings, so one switched elsewhere must be read back
    /// before it decides where a file opens.
    pub(super) fn reload_multi_window(&mut self) -> bool {
        if let Some(v) = self.tracker.store.as_ref().and_then(|s| s.get_value("multi_window")) {
            self.tracker.settings.multi_window = v == "1";
        }
        self.tracker.settings.multi_window
    }
}
