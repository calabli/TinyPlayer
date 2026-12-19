//! Player events and messages from the background: a file opening, files
//! handed over by Finder or a later launch, and the sleep timer.

use super::*;

impl App {
    /// A new file is open: reset what belonged to the last one, then start it
    /// where it should: carrying on from a multi-view slot, at the moment it
    /// was favorited, or where it was left (by the resume setting).
    pub(super) fn on_file_loaded(&mut self, now: f64) {
        let Some(player) = &mut self.player else { return };
        let path = &player.state.path;
        let key = crate::history::file_key(path);
        let bookmarks = match (&key, &self.tracker.store) {
            (Some(k), Some(st)) => st.bookmarks(k),
            _ => Vec::new(),
        };
        self.now = NowPlaying {
            fav: self.library.is_favorite_path(path),
            size: crate::library_ui::is_local_file(path)
                .then(|| std::fs::metadata(path).ok().map(|m| m.len()))
                .flatten(),
            // Chapters are read once its first frame is up (see settle_opening).
            marks: Marks { key, chapters: Vec::new(), bookmarks },
            opening_at_frame: Some((self.video.as_ref().map_or(0, |v| v.rendered), std::time::Instant::now())),
            ..NowPlaying::default()
        };
        player.set_ab_loop(self.now.ab);
        player.set_view(self.now.view);
        if self.vr.format.take().is_some() {
            player.set_panorama(false, &self.tracker.settings);
        }
        self.vr.pending = true;
        self.quick.crop = Crop::Off;
        player.set_crop(None);
        self.quick.reset_rotate(player);
        let resume = self.tracker.file_loaded(&player.state);
        match NextStart::take_for(&mut self.next_start, &player.state.path) {
            Some(StartFrom::TakeOver { position, paused }) => {
                // Taken over from a multi-view slot: it just carries on.
                player.seek_to(position, true);
                player.mpv.set_property_async("pause", if paused { "yes" } else { "no" });
            }
            Some(StartFrom::Favorite(at)) => {
                player.seek_to(at, true);
                let msg = tf("From the favorited moment {} · Home to restart", &[&fmt_time(at)]);
                self.osd = Some((msg, now, 3.5));
            }
            None => match resume {
                Resume::Resumed(pos) => {
                    player.seek_to(pos, true);
                    let msg = tf("Resumed at {} · Home to restart", &[&fmt_time(pos)]);
                    self.osd = Some((msg, now, 3.5));
                }
                Resume::Ask(pos) => self.now.resume_prompt = Some((pos, now)),
                Resume::None => {}
            },
        }
    }

    /// Once the opened file has shown its first frame, mpv answers calls
    /// again without waiting on this thread: reads what the opening left out.
    pub(super) fn settle_opening(&mut self) {
        let Some((at, since)) = self.now.opening_at_frame else { return };
        // Without a video surface nothing waits on rendering.
        let no_frame_yet = self.video.as_ref().is_some_and(|v| v.rendered <= at);
        if no_frame_yet && since.elapsed() < super::now_playing::OPENING_AT_MOST {
            return;
        }
        self.now.opening_at_frame = None;
        if let Some(p) = &self.player {
            self.now.marks.chapters = p.chapters();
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
            if self.playlist.generation() != generation { continue; }
            let pause_due = self.sleep.pause_due(std::time::Instant::now());
            let resume = self.player.as_ref().is_some_and(|p| {
                resume_after_scan(self.deferred_eof.take(), &self.playlist, &p.state, !self.pending_open.is_empty() || pause_due)
            });
            match files {
                Ok(files) => {
                    if self.playlist.merge_folder(generation, &name, files) {
                        self.side.scroll_to_current = true;
                        if resume { self.on_eof(); }
                    }
                }
                Err(err) => {
                    eprintln!("Folder scan failed: {err}");
                    self.show_osd(ctx, tr("Couldn't list folders"));
                }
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
                self.deferred_eof = None;
                self.show_osd(ctx, tr("Sleep timer: paused"));
                return;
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
                self.deferred_eof = None;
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

fn resume_after_scan(ended: Option<u64>, playlist: &Playlist, state: &crate::player::State, blocked: bool) -> bool {
    ended == Some(playlist.generation()) && !blocked && state.eof && !state.idle
        && playlist.items.first().is_some_and(|item| item.path == state.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_scan_resumes_only_the_ended_session() {
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["/media/a.mp4".into()], true);
        let mut state = crate::player::State { path: p.items[0].path.clone(), eof: true, ..Default::default() };
        let ended = Some(p.generation());
        assert!(resume_after_scan(ended, &p, &state, false));
        assert!(!resume_after_scan(None, &p, &state, false));
        assert!(!resume_after_scan(ended, &p, &state, true));
        state.eof = false;
        assert!(!resume_after_scan(ended, &p, &state, false));
        state.eof = true;
        p.set_files(&[state.path.clone()], true);
        assert!(!resume_after_scan(ended, &p, &state, false));
    }
    #[test]
    fn sleep_deadline_blocks_a_scan_even_before_the_timer_tick() {
        use crate::sleep_timer::{Mode, SleepTimer, Due};
        let mut timer = SleepTimer::default();
        let now = std::time::Instant::now();
        timer.set(Mode::Minutes(15), now);
        let deadline = now + std::time::Duration::from_secs(900);
        let mut p = Playlist::new(LoopMode::Off, false);
        p.set_files(&["/dir/a.mp4".into()], true);
        let state = crate::player::State { eof: true, paused: true, path: p.items[0].path.clone(), ..Default::default() };
        assert!(!resume_after_scan(Some(p.generation()), &p, &state, timer.pause_due(deadline)));
        assert_eq!(timer.tick(deadline), Some(Due::Pause));
        assert!(!resume_after_scan(None, &p, &state, timer.pause_due(deadline)));
    }

}
