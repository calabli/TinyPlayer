//! What is in each slot: loading, sound, maximizing, pause and seek.

use super::*;

impl MultiView {
    /// The video filling the whole area, if any (and still in the layout).
    pub(super) fn max_slot(&self) -> Option<(u32, Content)> {
        let c = self.maximized.filter(|c| *c != Content::Empty)?;
        self.layout.find(c).map(|id| (id, c))
    }

    /// Whether a video fills its slot.
    pub(super) fn is_filled(&self, content: Content) -> bool {
        self.filled.contains(&content)
    }

    /// Enlarges a video to fill its slot (cropping the black bars), or back.
    pub(super) fn toggle_fill(&mut self, content: Content, main: &Player) {
        let Some(p) = self.player(content, main) else { return };
        let on = !self.is_filled(content);
        p.set_fill(on);
        if on {
            self.filled.push(content);
        } else {
            self.filled.retain(|c| *c != content);
        }
        self.focus = content;
        self.menu = None;
    }

    /// With focus sound on, mutes every video but the focused one. It acts
    /// when the focus or the set of videos changes, so a mute button pressed
    /// in between stays as the user left it.
    pub(super) fn sync_sound(&mut self, main: &Player) {
        if !self.focus_sound || self.player(self.focus, main).is_none() {
            return;
        }
        let videos: Vec<Content> = self.layout.contents().into_iter().filter(|c| self.player(*c, main).is_some()).collect();
        if self.sound_set_for.as_ref().is_some_and(|(f, v)| *f == self.focus && *v == videos) {
            return;
        }
        for c in &videos {
            if let Some(p) = self.player(*c, main) {
                p.mpv.set_flag("mute", *c != self.focus);
            }
        }
        self.sound_set_for = Some((self.focus, videos));
    }

    pub(super) fn set_focus_sound(&mut self, on: bool, main: &Player) {
        self.focus_sound = on;
        self.sound_set_for = None;
        if !on {
            for p in self.players(main) {
                p.mpv.set_flag("mute", false);
            }
        }
    }

    /// Pauses every video (the sleep timer). Slots hidden by an enlarged one
    /// then stay paused when it's restored.
    pub fn pause_all(&mut self, main: &Player) {
        self.paused_by_max.clear();
        for p in self.players(main) {
            p.mpv.set_flag("pause", true);
        }
    }

    pub(super) fn enter_max(&mut self, content: Content, main: &Player) {
        self.maximized = Some(content);
        self.focus = content;
        self.menu = None;
        self.drag = None;
        let mut paused = Vec::new();
        for c in self.layout.contents() {
            let Some(p) = self.player(c, main) else { continue };
            if c == content {
                if p.state.eof {
                    p.seek_to(0.0, true);
                }
                p.mpv.set_flag("pause", false);
            } else {
                if !p.state.idle && !p.state.paused && !p.state.eof {
                    paused.push(c);
                }
                p.mpv.set_flag("pause", true);
            }
        }
        self.paused_by_max = paused;
    }

    pub(super) fn exit_max(&mut self, main: &Player) -> bool {
        if self.maximized.take().is_none() {
            return false;
        }
        let to_resume = std::mem::take(&mut self.paused_by_max);
        for c in to_resume {
            if let Some(p) = self.player(c, main)
                && !p.state.idle
                && !p.state.eof
            {
                p.mpv.set_flag("pause", false);
            }
        }
        true
    }

    pub(super) fn toggle_max(&mut self, content: Content, main: &Player) {
        if self.maximized == Some(content) {
            self.exit_max(main);
        } else {
            self.enter_max(content, main);
        }
    }

    /// Opens `path` in a slot. Returns false if the slot is the main one
    /// (the caller opens it in the main player as usual).
    pub fn load(&mut self, slot: u32, path: &str, ctx: &egui::Context, settings: &Settings, incognito: bool) -> Result<bool, String> {
        match self.layout.content(slot) {
            Some(Content::Main) | None => Ok(false),
            Some(Content::Pane(id)) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.tracker.set_incognito(incognito);
                    p.open(path);
                }
                self.focus = Content::Pane(id);
                Ok(true)
            }
            Some(Content::Empty) => {
                let pane = Pane::new(ctx, settings, incognito, path)?;
                self.next_pane += 1;
                let id = self.next_pane;
                self.panes.insert(id, pane);
                self.layout.set_content(slot, Content::Pane(id));
                self.focus = Content::Pane(id);
                Ok(true)
            }
        }
    }

    pub fn video_count(&self, main: &Player) -> usize {
        self.layout.contents().into_iter().filter(|c| !self.is_empty(*c, main)).count()
    }

    pub fn set_incognito(&mut self, incognito: bool) {
        for pane in self.panes.values_mut().chain(self.dead.iter_mut()) {
            pane.tracker.set_incognito(incognito);
        }
    }

    pub fn forget_replays(&mut self) {
        for pane in self.panes.values_mut().chain(self.dead.iter_mut()) {
            pane.tracker.forget_replays();
        }
    }

    pub fn forget_positions(&mut self) {
        for pane in self.panes.values_mut().chain(self.dead.iter_mut()) {
            pane.tracker.forget_positions();
        }
    }

    /// Progress tracking and events for the extra players. A slot whose file
    /// can't be opened is emptied; returns that file.
    pub fn pump(&mut self, main: Option<&Player>) -> Option<String> {
        let mut failed = Vec::new();
        for (id, pane) in &mut self.panes {
            for signal in pane.player.pump() {
                match signal {
                    Signal::Loaded => {
                        if let Resume::Resumed(pos) | Resume::Ask(pos) = pane.tracker.file_loaded(&pane.player.state) {
                            pane.player.seek_to(pos, true);
                        }
                    }
                    Signal::Closed => pane.tracker.finish(),
                    Signal::Failed(why) => {
                        pane.tracker.finish();
                        eprintln!("Couldn't open a video in multi-view: {why}");
                        failed.push(*id);
                    }
                    Signal::Screenshot(_) | Signal::Subtitles(_) => {}
                }
            }
            pane.tracker.tick(&pane.player.state);
        }
        let mut path = None;
        for id in failed {
            let content = Content::Pane(id);
            path = self.panes.get(&id).map(|p| p.path.clone()).or(path);
            if let (Some(slot), Some(main)) = (self.layout.find(content), main) {
                self.clear_slot(slot, content, main);
            }
        }
        path
    }

    /// Some progress couldn't be written yet, so `pump` must run again soon.
    pub fn waits_for_database(&self) -> bool {
        self.panes.values().any(|pane| pane.tracker.waits_for_database())
    }

    /// The video that has the focus, or the main one if that slot is empty.
    pub fn focused<'a>(&'a self, main: &'a Player) -> &'a Player {
        self.player(self.focus, main).unwrap_or(main)
    }

    /// The keyboard's or headset's media keys act like the buttons on the
    /// focused video: linked, on every one. Stop only pauses, as there's no
    /// single video to close.
    pub fn media_key(&mut self, cmd: crate::media_keys::Cmd, main: &Player) {
        use crate::media_keys::Cmd;
        let state = &self.focused(main).state;
        let playing = !state.idle && !state.paused && !state.eof;
        match cmd {
            Cmd::Toggle => self.toggle_pause(self.focus, main),
            Cmd::Play if !playing => self.toggle_pause(self.focus, main),
            Cmd::Pause if playing => self.toggle_pause(self.focus, main),
            Cmd::Stop => self.pause_all(main),
            Cmd::Play | Cmd::Pause | Cmd::Next | Cmd::Prev => {}
        }
    }

    pub(super) fn player<'a>(&'a self, content: Content, main: &'a Player) -> Option<&'a Player> {
        match content {
            Content::Main => Some(main),
            Content::Pane(id) => self.panes.get(&id).map(|p| &p.player),
            Content::Empty => None,
        }
    }

    /// A slot showing the empty "add video" screen: no video, or the main
    /// player with nothing open (its slot keeps its place for the next one).
    pub(super) fn is_empty(&self, content: Content, main: &Player) -> bool {
        match content {
            Content::Empty => true,
            Content::Main => main.state.idle,
            Content::Pane(id) => !self.panes.contains_key(&id),
        }
    }

    /// Back to the empty screen: the video stops, the slot stays.
    pub(super) fn clear_slot(&mut self, slot: u32, content: Content, main: &Player) {
        match content {
            Content::Main => {
                main.stop();
                main.set_fill(false);
            }
            Content::Pane(id) => {
                if let Some(p) = self.panes.remove(&id) {
                    self.dead.push(p);
                }
                self.layout.set_content(slot, Content::Empty);
            }
            Content::Empty => {}
        }
        if self.maximized == Some(content) {
            self.exit_max(main);
        }
        self.filled.retain(|c| *c != content);
        self.menu = None;
        if self.focus == content {
            self.focus = self
                .layout
                .contents()
                .into_iter()
                .find(|c| *c != content && !self.is_empty(*c, main))
                .unwrap_or(Content::Main);
        }
    }

    /// Whether any visible slot is actively playing, and whether any active
    /// playback has video (for keep-awake).
    pub fn playback_state(&self, main: &Player) -> (bool, bool) {
        let mut playing = false;
        let mut has_video = false;
        for p in self.players(main) {
            let s = &p.state;
            if !s.idle && !s.paused && !s.eof {
                playing = true;
                if s.width > 0 {
                    has_video = true;
                }
            }
        }
        (playing, has_video)
    }

    /// Every player currently on screen.
    pub(super) fn players<'a>(&'a self, main: &'a Player) -> Vec<&'a Player> {
        self.layout.contents().into_iter().filter_map(|c| self.player(c, main)).collect()
    }

    /// The players linked play/pause and seeking reach: every one, or only
    /// the enlarged video, so the slots it paused stay paused while hidden.
    pub(super) fn linked<'a>(&'a self, main: &'a Player) -> Vec<&'a Player> {
        match self.maximized {
            Some(c) => self.player(c, main).into_iter().collect(),
            None => self.players(main),
        }
    }

    /// Play/pause one slot, or all of them when linked.
    pub(super) fn toggle_pause(&self, content: Content, main: &Player) {
        let Some(p) = self.player(content, main) else { return };
        if self.link {
            let pause = !(p.state.paused || p.state.eof);
            for q in self.linked(main) {
                // A finished video starts over, as it does when unlinked.
                if !pause && q.state.eof {
                    q.seek_to(0.0, true);
                }
                q.mpv.set_flag("pause", pause);
            }
        } else {
            p.toggle_pause();
        }
    }

    pub(super) fn seek_to(&self, content: Content, main: &Player, secs: f64, exact: bool) {
        if self.link {
            for q in self.linked(main) {
                q.seek_to(secs.min(q.state.duration.max(0.0)), exact);
            }
        } else if let Some(p) = self.player(content, main) {
            p.seek_to(secs, exact);
        }
    }

    pub(super) fn seek_by(&self, content: Content, main: &Player, delta: f64) {
        if self.link {
            if let Some(p) = self.player(content, main) {
                self.seek_to(content, main, (p.state.position + delta).max(0.0), true);
            }
        } else if let Some(p) = self.player(content, main) {
            p.seek_by(delta);
        }
    }

    /// Releases panes that were closed, while the GL context is current.
    /// Runs every frame, multi-view or not: turning it off closes its panes
    /// too, and they must stop then, not when it's next turned on.
    pub fn reap(&mut self, gl: Option<&glow::Context>) {
        for pane in self.dead.drain(..) {
            self.spare.extend(pane.destroy(gl));
        }
    }

    /// On exit: every extra player stops and frees its GL objects.
    pub fn shut_down(&mut self, gl: Option<&glow::Context>) {
        self.dead.extend(self.panes.drain().map(|(_, p)| p));
        self.reap(gl);
        if let Some(gl) = gl {
            for video in self.spare.drain(..) {
                video.destroy(gl);
            }
        }
    }

    pub(super) fn close_slot(&mut self, slot: u32) {
        self.layout.remove(slot);
        if self.layout.find(self.focus).is_none() || self.focus == Content::Empty {
            self.focus = Content::Main;
        }
    }

    pub(super) fn apply_preset(&mut self, preset: Preset, main: &Player) {
        self.exit_max(main);
        let mut order = vec![Content::Main];
        order.extend(self.layout.contents().into_iter().filter(|c| matches!(c, Content::Pane(_))));
        let leftover = self.layout.apply_preset(preset, &order);
        for c in leftover {
            if let Content::Pane(id) = c
                && let Some(p) = self.panes.remove(&id) {
                    self.dead.push(p);
                }
        }
        if self.layout.find(self.focus).is_none() {
            self.focus = Content::Main;
        }
    }
}
