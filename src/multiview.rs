//! Multi-view: several videos in one window, each with its own player,
//! sound, progress and volume. The main player keeps its playlist, history
//! and media keys; extra slots ("panes") are independent mpv instances.
//!
//! In multi-view each slot has a small control bar of its own, and keys go
//! to the focused slot (blue outline). The big control bar is hidden; turning
//! multi-view off brings back the full single-video player. Each video can
//! fill its own slot (double-click), cropping its black bars away.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, ViewportCommand, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureId, pos2, vec2};
use eframe::glow;

use crate::app::fmt_time;
use crate::history::Settings;
use crate::i18n::{tf, tr};
use crate::icons::{self, Icon};
use crate::mpv::{Event, RenderContext};
use crate::player::Player;
use crate::session::{Resume, Tracker};
use crate::split_layout::{Content, Dir, Divider, Layout, MAX_SLOTS, Preset};
use crate::library_ui::elide;
use crate::theme::{self, ACCENT, TEXT, TEXT_2, TEXT_3};
use crate::video::VideoTarget;

/// Height of the multi-view bar at the top of the window.
const TOP_H: f32 = 40.0;
const MINI_H: f32 = 30.0;
const HEADER_H: f32 = 26.0;
/// New panes start quieter: several soundtracks add up.
const PANE_VOLUME: f64 = 50.0;

type ProcAddr = Arc<dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void + Send + Sync>;

/// An extra player with its own render target.
struct Pane {
    // Field order matters: the render context must drop before the player.
    render: Option<RenderContext>,
    video: Option<VideoTarget>,
    player: Player,
    tracker: Tracker,
    error: Option<String>,
    /// Opened once the render context exists: mpv's embedded video output
    /// gives up on a file that starts before it has somewhere to draw.
    pending: Option<String>,
}

impl Pane {
    fn new(ctx: &egui::Context, settings: &Settings, incognito: bool, path: &str) -> Result<Self, String> {
        let player = Player::new()?;
        let wake = ctx.clone();
        player.mpv.set_wakeup(Box::new(move || wake.request_repaint()));
        player.apply_settings(settings);
        player.set_volume(PANE_VOLUME);
        Ok(Self {
            render: None,
            video: None,
            player,
            tracker: Tracker::for_pane(settings.clone(), incognito),
            error: None,
            pending: Some(path.to_string()),
        })
    }

    /// GL objects are made on the UI thread, where the context is current.
    fn ensure_gl(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame, gpa: &ProcAddr, spare: &mut Vec<VideoTarget>) {
        if self.render.is_some() || self.error.is_some() {
            return;
        }
        let Some(gl) = frame.gl().cloned() else { return };
        let repaint = ctx.clone();
        match RenderContext::new(&self.player.mpv, gpa.clone(), Box::new(move || repaint.request_repaint())) {
            Ok(r) => self.render = Some(r),
            Err(e) => {
                self.error = Some(e);
                return;
            }
        }
        match spare.pop().map_or_else(|| VideoTarget::new(&gl, frame), Ok) {
            Ok(v) => self.video = Some(v),
            Err(e) => self.error = Some(e),
        }
        if let Some(path) = self.pending.take() {
            self.player.open(&path);
        }
    }

    /// Opens a file now if the pane can draw, else as soon as it can.
    fn open(&mut self, path: &str) {
        if self.render.is_some() {
            self.player.open(path);
        } else {
            self.pending = Some(path.to_string());
        }
    }

    /// Stops the pane and hands back its video target for the next pane.
    fn destroy(mut self, gl: Option<&glow::Context>) -> Option<VideoTarget> {
        self.tracker.finish();
        self.player.stop();
        self.render = None;
        let mut video = self.video.take()?;
        video.release(gl?);
        Some(video)
    }
}

enum Drag {
    Divider(Divider),
    /// Dragging a slot's title to swap it with another.
    Swap { from: u32, start: Pos2, moved: bool },
    MoveFloat { id: u32, grab: egui::Vec2 },
    ResizeFloat { id: u32 },
}

#[derive(Default)]
pub struct Actions {
    /// Pick a file for this slot.
    pub open_file_for: Option<u32>,
    /// Load this file into this slot (from the playlist menu).
    pub load: Option<(u32, String)>,
    pub back: bool,
    pub osd: Option<String>,
    /// The multi-view switch was turned off; the app decides what follows.
    pub exit: bool,
}

/// What turning multi-view off leads to.
#[derive(Debug, PartialEq)]
pub enum Exit {
    /// More than one video is playing: they'd have to be closed first.
    Blocked,
    /// The main player's video (or nothing) carries on as a single video.
    Main,
    /// The one video left is in another slot: the main player takes it over.
    Pane { path: String, position: f64, paused: bool },
}

pub struct MultiView {
    pub on: bool,
    pub layout: Layout,
    panes: HashMap<u32, Pane>,
    next_pane: u32,
    focus: Content,
    /// Play/pause, seeking and speed go to every slot.
    link: bool,
    /// Add-video menu: (slot, anchor).
    menu: Option<(u32, Pos2)>,
    menu_fresh: bool,
    drag: Option<Drag>,
    /// Panes waiting for the GL context to be released.
    dead: Vec<Pane>,
    /// Video targets of closed panes, for new ones to reuse.
    spare: Vec<VideoTarget>,
    /// The area slots were laid out in last frame.
    grid: Rect,
    /// One video blown up to fill the whole area; the others are paused.
    maximized: Option<Content>,
    /// Slots paused automatically on maximize, resumed on restore.
    paused_by_max: Vec<Content>,
    /// Per-slot control bars only show when the pointer is at a slot's bottom.
    hide_bars: bool,
    /// Videos enlarged to fill their slot, black bars cropped away.
    filled: Vec<Content>,
    /// Only the focused video has sound; the others are muted.
    focus_sound: bool,
    /// The focus and videos the mutes were last set for.
    sound_set_for: Option<(Content, Vec<Content>)>,
    frameless_toolbar: bool,
    /// Where files being dragged in are, to mark the slot they'll replace.
    pub drop_at: Option<Pos2>,
}

impl Default for MultiView {
    fn default() -> Self {
        Self {
            on: false,
            layout: Layout::single(Content::Main),
            panes: HashMap::new(),
            next_pane: 0,
            focus: Content::Main,
            link: false,
            menu: None,
            menu_fresh: false,
            drag: None,
            dead: Vec::new(),
            spare: Vec::new(),
            grid: Rect::NOTHING,
            maximized: None,
            paused_by_max: Vec::new(),
            hide_bars: false,
            filled: Vec::new(),
            focus_sound: false,
            sound_set_for: None,
            frameless_toolbar: false,
            drop_at: None,
        }
    }
}

impl MultiView {
    pub fn enable(&mut self) {
        self.on = true;
        self.layout = Layout::single(Content::Main);
        self.layout.apply_preset(Preset::LeftRight, &[Content::Main]);
        self.focus = Content::Main;
    }

    /// Back to one video: extra players stop, the main one keeps playing.
    pub fn disable(&mut self, main: Option<&Player>) {
        if self.filled.contains(&Content::Main)
            && let Some(m) = main {
                m.set_fill(false);
            }
        self.filled.clear();
        if self.focus_sound {
            // Whatever plays on alone has its sound back.
            if let Some(m) = main {
                m.mpv.set_flag("mute", false);
            }
        }
        self.focus_sound = false;
        self.sound_set_for = None;
        self.on = false;
        self.dead.extend(self.panes.drain().map(|(_, p)| p));
        self.layout = Layout::single(Content::Main);
        self.focus = Content::Main;
        self.link = false;
        self.menu = None;
        self.drag = None;
        self.maximized = None;
        self.paused_by_max.clear();
    }

    /// What turning multi-view off would do now.
    pub fn exit_plan(&self, main: &Player) -> Exit {
        let videos: Vec<Content> = self.layout.contents().into_iter().filter(|c| !self.is_empty(*c, main)).collect();
        match videos[..] {
            [Content::Pane(id)] => match self.panes.get(&id).map(|p| &p.player.state) {
                Some(s) if !s.path.is_empty() => Exit::Pane { path: s.path.clone(), position: s.position, paused: s.paused },
                _ => Exit::Main,
            },
            [] | [_] => Exit::Main,
            _ => Exit::Blocked,
        }
    }

    /// The video filling the whole area, if any (and still in the layout).
    fn max_slot(&self) -> Option<(u32, Content)> {
        let c = self.maximized.filter(|c| *c != Content::Empty)?;
        self.layout.find(c).map(|id| (id, c))
    }

    /// Whether a video fills its slot.
    fn is_filled(&self, content: Content) -> bool {
        self.filled.contains(&content)
    }

    /// Enlarges a video to fill its slot (cropping the black bars), or back.
    fn toggle_fill(&mut self, content: Content, main: &Player) {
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
    fn sync_sound(&mut self, main: &Player) {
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

    fn set_focus_sound(&mut self, on: bool, main: &Player) {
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

    fn enter_max(&mut self, content: Content, main: &Player) {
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

    fn exit_max(&mut self, main: &Player) -> bool {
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

    fn toggle_max(&mut self, content: Content, main: &Player) {
        if self.maximized == Some(content) {
            self.exit_max(main);
        } else {
            self.enter_max(content, main);
        }
    }

    /// The toolbar overlays the slots when the window has no title bar.
    fn grid_rect(stage: Rect, frameless: bool) -> Rect {
        if frameless {
            stage
        } else {
            Rect::from_min_max(pos2(stage.left(), stage.top() + TOP_H), stage.max).shrink(2.0)
        }
    }

    /// Where the main video goes (a leaf, a floating window or the whole stage).
    pub fn main_rect(&self, stage: Rect, frameless: bool) -> Option<Rect> {
        let grid = Self::grid_rect(stage, frameless);
        if let Some((_, c)) = self.max_slot() {
            return (c == Content::Main).then_some(grid);
        }
        let (leaves, _) = self.layout.rects(grid);
        leaves
            .iter()
            .find(|(_, c, _)| *c == Content::Main)
            .map(|(_, _, r)| *r)
            .or_else(|| {
                self.layout.floats.iter().find(|f| f.content == Content::Main).map(|f| Layout::float_rect(f, grid))
            })
    }

    /// The slot under a point (floating windows first).
    pub fn slot_at(&self, pos: Pos2) -> Option<(u32, Content)> {
        if let Some(slot) = self.max_slot() {
            return self.grid.contains(pos).then_some(slot);
        }
        for f in self.layout.floats.iter().rev() {
            if Layout::float_rect(f, self.grid).contains(pos) {
                return Some((f.id, f.content));
            }
        }
        let (leaves, _) = self.layout.rects(self.grid);
        leaves.into_iter().find(|(_, _, r)| r.contains(pos)).map(|(id, c, _)| (id, c))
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

    /// Progress tracking and events for the extra players.
    pub fn pump(&mut self) {
        for pane in self.panes.values_mut() {
            for ev in pane.player.pump() {
                match ev {
                    Event::FileLoaded => {
                        if let Resume::Resumed(pos) | Resume::Ask(pos) = pane.tracker.file_loaded(&pane.player.state) {
                            pane.player.seek_to(pos, true);
                        }
                    }
                    Event::EndFile => pane.tracker.finish(),
                    _ => {}
                }
            }
            pane.tracker.tick(&pane.player.state);
        }
    }

    fn player<'a>(&'a self, content: Content, main: &'a Player) -> Option<&'a Player> {
        match content {
            Content::Main => Some(main),
            Content::Pane(id) => self.panes.get(&id).map(|p| &p.player),
            Content::Empty => None,
        }
    }

    /// A slot showing the empty "add video" screen: no video, or the main
    /// player with nothing open (its slot keeps its place for the next one).
    fn is_empty(&self, content: Content, main: &Player) -> bool {
        match content {
            Content::Empty => true,
            Content::Main => main.state.idle,
            Content::Pane(id) => !self.panes.contains_key(&id),
        }
    }

    /// Back to the empty screen: the video stops, the slot stays.
    fn clear_slot(&mut self, slot: u32, content: Content, main: &Player) {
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
    fn players<'a>(&'a self, main: &'a Player) -> Vec<&'a Player> {
        self.layout.contents().into_iter().filter_map(|c| self.player(c, main)).collect()
    }

    /// The players linked play/pause and seeking reach: every one, or only
    /// the enlarged video, so the slots it paused stay paused while hidden.
    fn linked<'a>(&'a self, main: &'a Player) -> Vec<&'a Player> {
        match self.maximized {
            Some(c) => self.player(c, main).into_iter().collect(),
            None => self.players(main),
        }
    }

    /// Play/pause one slot, or all of them when linked.
    fn toggle_pause(&self, content: Content, main: &Player) {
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

    fn seek_to(&self, content: Content, main: &Player, secs: f64, exact: bool) {
        if self.link {
            for q in self.linked(main) {
                q.seek_to(secs.min(q.state.duration.max(0.0)), exact);
            }
        } else if let Some(p) = self.player(content, main) {
            p.seek_to(secs, exact);
        }
    }

    fn seek_by(&self, content: Content, main: &Player, delta: f64) {
        if self.link {
            if let Some(p) = self.player(content, main) {
                self.seek_to(content, main, (p.state.position + delta).max(0.0), true);
            }
        } else if let Some(p) = self.player(content, main) {
            p.seek_by(delta);
        }
    }

    /// Keys for the focused slot. Returns an OSD message and whether to restore the window frame.
    pub fn handle_keys(&mut self, ctx: &egui::Context, keys: &[Key], main: &Player, frameless: bool) -> (Option<String>, bool) {
        let mut osd = None;
        let mut exit_frameless = false;
        for key in keys {
            let focus = self.focus;
            match key {
                // The focused video fills its slot, or goes back.
                Key::F | Key::Enter => {
                    self.toggle_fill(focus, main);
                    continue;
                }
                // Toggle single-screen full-player view for the focused slot.
                Key::Z => {
                    if !self.is_empty(focus, main) {
                        self.toggle_max(focus, main);
                        osd = Some(if self.maximized.is_some() {
                            tr("Enlarge in the window").into()
                        } else {
                            tr("Back to multi-view").into()
                        });
                    }
                    continue;
                }
                Key::Escape => {
                    if self.menu.take().is_some() {
                        continue;
                    }
                    if self.is_filled(focus) {
                        self.toggle_fill(focus, main);
                    } else if !self.exit_max(main) {
                        if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                        } else {
                            exit_frameless = frameless;
                        }
                    }
                    continue;
                }
                Key::Tab => {
                    // Move focus to the next slot with a video (even if current focus is empty).
                    let shown: Vec<Content> = self.layout.contents().into_iter().filter(|c| !self.is_empty(*c, main)).collect();
                    if !shown.is_empty() {
                        let next = shown.iter().position(|c| *c == focus).map_or(0, |i| (i + 1) % shown.len());
                        self.focus = shown[next];
                    }
                    continue;
                }
                _ => {}
            }
            let Some(p) = self.player(focus, main) else { continue };
            match key {
                Key::Space | Key::K => {
                    self.toggle_pause(focus, main);
                    osd = Some(if p.state.paused || p.state.eof { "PLAY".into() } else { "PAUSE".into() });
                }
                Key::ArrowLeft | Key::ArrowRight => {
                    let d = if *key == Key::ArrowLeft { -5.0 } else { 5.0 };
                    self.seek_by(focus, main, d);
                    osd = Some(format!("{} 5s", if d < 0.0 { "<<" } else { ">>" }));
                }
                Key::ArrowUp | Key::ArrowDown => {
                    let v = (p.state.volume + if *key == Key::ArrowUp { 5.0 } else { -5.0 }).clamp(0.0, 150.0);
                    p.set_volume(v);
                    osd = Some(format!("VOLUME  {}%", v.round()));
                }
                Key::M => {
                    p.toggle_mute();
                    osd = Some(if p.state.muted { "UNMUTE".into() } else { "MUTE".into() });
                }
                Key::E if ctx.input(|i| i.modifiers.command) => {
                    osd = Some(crate::library_ui::reveal_playing(&p.state.path).into());
                }
                // One frame at a time, in the focused video only (even when linked).
                Key::Comma | Key::Period if !ctx.input(|i| i.modifiers.command) => {
                    let forward = *key == Key::Period;
                    p.frame_step(forward);
                    osd = Some(if forward { tr("Next frame").into() } else { tr("Previous frame").into() });
                }
                _ => {}
            }
        }
        (osd, exit_frameless)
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

    fn close_slot(&mut self, slot: u32) {
        self.layout.remove(slot);
        if self.layout.find(self.focus).is_none() || self.focus == Content::Empty {
            self.focus = Content::Main;
        }
    }

    fn apply_preset(&mut self, preset: Preset, main: &Player) {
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

    // ---- Drawing -------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
        gpa: Option<&ProcAddr>,
        stage: Rect,
        main: &Player,
        main_texture: Option<TextureId>,
        playlist: &[(String, String)],
        chrome: bool,
        frameless: bool,
    ) -> Actions {
        let mut out = Actions::default();
        let ctx = ui.ctx().clone();
        self.reap(frame.gl().map(|g| g.as_ref()));
        let grid = Self::grid_rect(stage, frameless);
        self.grid = grid;
        // A pane that's gone no longer fills anything.
        let contents = self.layout.contents();
        self.filled.retain(|c| contents.contains(c));
        let p = ui.painter().clone();
        p.rect_filled(stage, 0.0, Color32::BLACK);

        if let Some(gpa) = gpa {
            for pane in self.panes.values_mut() {
                pane.ensure_gl(&ctx, frame, gpa, &mut self.spare);
            }
        }
        let ppp = ctx.pixels_per_point();
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        self.frameless_toolbar = frameless && pointer.is_some_and(|q| {
            let reveal_height = if self.frameless_toolbar { TOP_H } else { 8.0 };
            stage.contains(q) && q.y < stage.top() + reveal_height
        });
        let show_toolbar = !frameless || self.frameless_toolbar;

        // ---- One video filling the area ----
        if self.maximized.is_some() && self.max_slot().is_none() {
            self.exit_max(main);
        }
        if let Some((id, content)) = self.max_slot() {
            self.focus = content;
            let empty = self.is_empty(content, main);
            self.draw_video(&p, frame, content, grid, main_texture, ppp, empty);
            self.slot_chrome(ui, &p, id, content, grid, false, main, chrome, pointer, frameless);
            if frameless && chrome {
                self.floating_restore_pill(ui, &p, grid, main);
            }
            if show_toolbar {
                self.top_bar(ui, &p, stage, main, &mut out, frameless);
            }
            self.sync_sound(main);
            self.hide_cursor(&ctx, grid, main, chrome, pointer, frameless);
            self.drop_hint(&p, main);
            return out;
        }

        // ---- Leaves ----
        // ---- Leaves (videos, chrome, dividers) ----
        let (leaves, dividers) = self.layout.rects(grid);
        let floats = self.layout.floats.clone();
        let float_rects: Vec<Rect> = floats.iter().map(|f| Layout::float_rect(f, grid)).collect();
        let leaf_pointer = pointer.filter(|q| !float_rects.iter().any(|r| r.contains(*q)));
        for (_, content, r) in &leaves {
            let empty = self.is_empty(*content, main);
            self.draw_video(&p, frame, *content, *r, main_texture, ppp, empty);
        }
        for (id, content, r) in &leaves {
            self.slot_chrome(ui, &p, *id, *content, *r, false, main, chrome, leaf_pointer, frameless);
        }
        for d in &dividers {
            let resp = ui.interact(d.rect, ui.scope_id().with(("mv_div", d.split)), Sense::drag());
            let hot = (resp.hovered() && leaf_pointer.is_some()) || resp.dragged();
            if hot {
                ctx.set_cursor_icon(if d.dir == Dir::H { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
                p.rect_filled(d.rect, 0.0, theme::accent_alpha(150));
            }
            if resp.drag_started() {
                self.drag = Some(Drag::Divider(*d));
            }
        }
        // ---- Floats on top of everything ----
        for (f, r) in floats.iter().zip(float_rects.iter().copied()) {
            if !frameless {
                p.rect_filled(r.expand(1.0), 4.0, theme::line());
            }
            let empty = self.is_empty(f.content, main);
            self.draw_video(&p, frame, f.content, r, main_texture, ppp, empty);
            self.slot_chrome(ui, &p, f.id, f.content, r, true, main, chrome, pointer, frameless);
        }

        self.handle_drag(&ctx, &p, grid, pointer);
        if show_toolbar {
            self.top_bar(ui, &p, stage, main, &mut out, frameless);
        }
        self.add_menu(ui, playlist, &mut out);
        self.sync_sound(main);
        self.hide_cursor(&ctx, grid, main, chrome, pointer, frameless);
        self.drop_hint(&p, main);
        out
    }

    /// Outlines the slot that files being dragged in will go to.
    fn drop_hint(&self, p: &egui::Painter, main: &Player) {
        let Some((id, content)) = self.drop_at.and_then(|q| self.slot_at(q)) else { return };
        let Some(r) = self.slot_rect(id) else { return };
        p.rect_filled(r, 3.0, theme::scrim(120));
        p.rect_stroke(r, 3.0, Stroke::new(3.0, ACCENT), StrokeKind::Inside);
        let text = if self.is_empty(content, main) { tr("Drop to play here") } else { tr("Drop to replace this video") };
        p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(16.0), TEXT);
    }

    /// Where a slot is on screen now.
    fn slot_rect(&self, id: u32) -> Option<Rect> {
        if self.max_slot().is_some_and(|(s, _)| s == id) {
            return Some(self.grid);
        }
        if let Some(f) = self.layout.floats.iter().find(|f| f.id == id) {
            return Some(Layout::float_rect(f, self.grid));
        }
        let (leaves, _) = self.layout.rects(self.grid);
        leaves.into_iter().find(|(s, _, _)| *s == id).map(|(_, _, r)| r)
    }

    /// Hides the pointer over a playing video once the mouse rests.
    fn hide_cursor(&self, ctx: &egui::Context, area: Rect, main: &Player, chrome: bool, pointer: Option<Pos2>, frameless: bool) {
        if chrome || self.drag.is_some() || self.menu.is_some() || self.frameless_toolbar {
            return;
        }
        let Some(q) = pointer.filter(|q| area.contains(*q)) else { return };
        let Some((id, content)) = self.slot_at(q) else { return };
        if frameless && self.slot_rect(id).is_some_and(|r| q.y <= r.top() + HEADER_H + 6.0 || q.y >= r.bottom() - MINI_H - 24.0) {
            return;
        }
        let playing = self.player(content, main).is_some_and(|pl| frameless || (!pl.state.paused && !pl.state.eof));
        if playing {
            ctx.set_cursor_icon(CursorIcon::None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_video(&mut self, p: &egui::Painter, frame: &mut eframe::Frame, content: Content, r: Rect, main_tex: Option<TextureId>, ppp: f32, empty: bool) {
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let content = if empty { Content::Empty } else { content };
        match content {
            Content::Main => {
                if let Some(t) = main_tex {
                    p.image(t, r, uv, Color32::WHITE);
                }
            }
            Content::Pane(id) => {
                let Some(pane) = self.panes.get_mut(&id) else { return };
                if let Some(e) = &pane.error {
                    p.text(r.center(), Align2::CENTER_CENTER, e, FontId::proportional(12.0), TEXT_2);
                    return;
                }
                if pane.player.state.idle {
                    return;
                }
                if let (Some(video), Some(render), Some(gl)) = (&mut pane.video, &pane.render, frame.gl().cloned()) {
                    let px = [(r.width() * ppp).round() as i32, (r.height() * ppp).round() as i32];
                    if let Ok(t) = video.update(&gl, frame, render, px, None) {
                        p.image(t, r, uv, Color32::WHITE);
                    }
                }
            }
            Content::Empty => {
                p.rect_filled(r, 3.0, theme::panel());
                p.rect_stroke(r, 3.0, Stroke::new(1.0, Color32::from_rgb(0x30, 0x36, 0x3D)), StrokeKind::Inside);
                p.text(r.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, "+", FontId::proportional(24.0), TEXT_2);
                p.text(r.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, tr("Add a video"), FontId::proportional(13.0), TEXT_2);
                p.text(r.center() + vec2(0.0, 34.0), Align2::CENTER_CENTER, tr("Click or drop a file"), FontId::proportional(11.0), TEXT_3);
            }
        }
    }

    /// Focus outline, header (title + tools), mini control bar.
    #[allow(clippy::too_many_arguments)]
    fn slot_chrome(
        &mut self,
        ui: &mut egui::Ui,
        p: &egui::Painter,
        id: u32,
        content: Content,
        r: Rect,
        floating: bool,
        main: &Player,
        chrome: bool,
        pointer: Option<Pos2>,
        frameless: bool,
    ) {
        let ctx = ui.ctx().clone();
        let body = ui.interact(r, ui.scope_id().with(("mv_slot", id)), Sense::click());
        let hovered = pointer.is_some_and(|q| r.contains(q));
        let empty = self.is_empty(content, main);
        if body.clicked() {
            if empty {
                if self.menu.map(|(s, _)| s) == Some(id) {
                    self.menu = None;
                } else {
                    self.menu = Some((id, body.interact_pointer_pos().unwrap_or(r.center())));
                    self.menu_fresh = true;
                }
            } else {
                // Clicking a video focuses it and toggles play/pause; a
                // double-click toggles twice (no net change) and fills the slot.
                self.focus = content;
                self.menu = None;
                self.toggle_pause(content, main);
            }
        }
        // Double-click: the video fills its slot, or goes back.
        if body.double_clicked() && !empty {
            self.toggle_fill(content, main);
        }
        if empty {
            if hovered {
                p.rect_stroke(r, 3.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            // An empty slot can still be closed (if it isn't the last). The
            // main player's slot stays, to show its next video.
            if self.layout.slot_count() > 1 && hovered && content != Content::Main {
                let x = Rect::from_min_size(pos2(r.right() - 28.0, r.top() + 4.0), vec2(24.0, 20.0));
                if tool_button(ui, p, x, ("mv_close", id), Tool::Close, tr("Off")) {
                    self.close_slot(id);
                }
            }
            return;
        }
        let Some(s) = self.player(content, main).map(|pl| pl.state.clone()) else { return };
        let focused = self.focus == content;
        let at_top = hovered && pointer.is_some_and(|q| q.y <= r.top() + HEADER_H + 6.0);
        let at_bottom = hovered && pointer.is_some_and(|q| q.y >= r.bottom() - MINI_H - 24.0);
        if focused && (!frameless || at_top || at_bottom) {
            p.rect_stroke(r, 6.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
        }

        // ---- Header: title (drag to swap / move) and tools ----
        // Like the bar, it hides while the mouse rests.
        let show_header = if frameless { at_top } else { (hovered && chrome) || floating };
        if show_header {
            let head = Rect::from_min_size(r.min, vec2(r.width(), HEADER_H));
            p.rect_filled(head, 0.0, theme::glass(195));
            let tools = self.tool_list(content, floating);
            let tools_w = tools.len() as f32 * 26.0 + 4.0;
            let title_w = (r.width() - tools_w - 16.0).max(20.0);
            let title = elide(p, &s.title, FontId::proportional(12.0), title_w);
            p.text(pos2(r.left() + 8.0, head.center().y), Align2::LEFT_CENTER, title, FontId::proportional(12.0), TEXT);
            let grab = Rect::from_min_size(head.min, vec2((r.width() - tools_w).max(10.0), HEADER_H));
            let gr = ui.interact(grab, ui.scope_id().with(("mv_grab", id)), Sense::click_and_drag());
            if gr.hovered() {
                ctx.set_cursor_icon(CursorIcon::Grab);
            }
            if gr.drag_started() {
                let start = gr.interact_pointer_pos().unwrap_or(r.center());
                self.drag = Some(if floating {
                    Drag::MoveFloat { id, grab: start - r.min }
                } else {
                    Drag::Swap { from: id, start, moved: false }
                });
            }
            if gr.clicked() {
                self.focus = content;
            }
            let mut x = r.right() - 4.0 - tools.len() as f32 * 26.0;
            for (tool, tip) in tools {
                let br = Rect::from_min_size(pos2(x, head.top() + 3.0), vec2(24.0, 20.0));
                if tool_button(ui, p, br, ("mv_tool", id, tool as u8), tool, tip) {
                    match tool {
                        Tool::SplitH => {
                            self.layout.split(id, Dir::H);
                        }
                        Tool::SplitV => {
                            self.layout.split(id, Dir::V);
                        }
                        Tool::Float => {
                            self.layout.float(id);
                        }
                        Tool::Dock => {
                            let beside = self.layout.find(self.focus).filter(|_| self.focus != content);
                            self.layout.dock(id, beside);
                        }
                        Tool::Close => self.clear_slot(id, content, main),
                        Tool::Max | Tool::Restore => self.toggle_max(content, main),
                        Tool::Fill | Tool::Unfill => self.toggle_fill(content, main),
                    }
                }
                x += 26.0;
            }
        }
        if floating && (!frameless || at_bottom) {
            // Resize from the bottom-right corner.
            let grip = Rect::from_min_size(r.max - vec2(14.0, 14.0), vec2(14.0, 14.0));
            let g = ui.interact(grip, ui.scope_id().with(("mv_grip", id)), Sense::drag());
            p.add(egui::Shape::convex_polygon(
                vec![grip.right_top(), grip.right_bottom(), grip.left_bottom()],
                Color32::from_white_alpha(if g.hovered() { 200 } else { 110 }),
                Stroke::NONE,
            ));
            if g.hovered() || g.dragged() {
                ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
            }
            if g.drag_started() {
                self.drag = Some(Drag::ResizeFloat { id });
            }
        }

        // ---- Mini control bar ----
        // Each bar hides on its own once the mouse rests or leaves the video.
        let show_bar = if frameless {
            at_bottom || ["mv_seek", "mv_vol"].into_iter().any(|name| {
                let id = ui.scope_id().with((name, id));
                ctx.is_being_dragged(id) || ctx.drag_stopped_id() == Some(id)
            })
        } else if self.hide_bars {
            at_bottom
        } else {
            (hovered && chrome) || at_bottom || s.paused
        };
        if !show_bar || r.height() < MINI_H + HEADER_H {
            return;
        }
        let bar = Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - MINI_H - 6.0), pos2(r.right() - 8.0, r.bottom() - 6.0));
        p.rect_filled(bar, 12.0, theme::glass(206));
        p.rect_stroke(bar, 12.0, theme::glass_stroke(), StrokeKind::Inside);
        let cy = bar.center().y;
        let mut x = bar.left() + 6.0;
        // Play / pause
        let pp = Rect::from_center_size(pos2(x + 11.0, cy), vec2(22.0, 22.0));
        let ppr = ui.interact(pp, ui.scope_id().with(("mv_pp", id)), Sense::click());
        icons::draw(p, if s.paused || s.eof { Icon::Play } else { Icon::Pause }, pp.center(), 13.0, if ppr.hovered() { ACCENT } else { TEXT });
        if ppr.clicked() {
            self.toggle_pause(content, main);
            self.focus = content;
        }
        x += 26.0;
        let narrow = r.width() < 300.0;
        let vol_w = if narrow { 0.0 } else { 56.0 };
        let time_txt = format!("{} / {}", fmt_time(s.position), fmt_time(s.duration));
        let time_w = if narrow { 0.0 } else { 92.0 };
        let fs_w = 24.0;
        let max_w = 26.0;
        let right_w = 22.0 + vol_w + if narrow { 0.0 } else { 34.0 } + fs_w + max_w;
        // Progress
        let track = Rect::from_min_max(pos2(x, cy - 8.0), pos2(bar.right() - right_w - time_w - 10.0, cy + 8.0));
        if track.width() > 20.0 && s.duration > 0.0 {
            let tr_ = ui.interact(track, ui.scope_id().with(("mv_seek", id)), Sense::click_and_drag());
            let f = (s.position / s.duration).clamp(0.0, 1.0) as f32;
            p.line_segment([pos2(track.left(), cy), pos2(track.right(), cy)], Stroke::new(3.0, Color32::from_white_alpha(50)));
            p.line_segment([pos2(track.left(), cy), pos2(track.left() + f * track.width(), cy)], Stroke::new(3.0, if focused { ACCENT } else { TEXT }));
            if tr_.hovered() || tr_.dragged() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if let Some(q) = tr_.interact_pointer_pos() {
                let t = ((q.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64 * s.duration;
                if tr_.dragged() {
                    self.seek_to(content, main, t, false);
                }
                if tr_.drag_stopped() || tr_.clicked() {
                    self.seek_to(content, main, t, true);
                    self.focus = content;
                }
            }
        }
        if !narrow {
            p.text(pos2(track.right() + 8.0, cy), Align2::LEFT_CENTER, time_txt, FontId::monospace(10.0), TEXT);
        }
        // Mute + volume
        let mut vx = bar.right() - right_w;
        let mute = Rect::from_center_size(pos2(vx + 11.0, cy), vec2(22.0, 22.0));
        let mr = ui.interact(mute, ui.scope_id().with(("mv_mute", id)), Sense::click());
        let vicon = if s.muted || s.volume <= 0.0 { Icon::Muted } else { Icon::Volume };
        icons::draw(p, vicon, mute.center(), 13.0, if mr.hovered() { ACCENT } else { TEXT });
        if mr.clicked() {
            if let Some(pl) = self.player(content, main) {
                pl.toggle_mute();
            }
            self.focus = content;
        }
        vx += 24.0;
        if !narrow {
            let vol = Rect::from_min_size(pos2(vx, cy - 8.0), vec2(vol_w, 16.0));
            let vr = ui.interact(vol, ui.scope_id().with(("mv_vol", id)), Sense::click_and_drag());
            let frac = if s.muted { 0.0 } else { (s.volume / 100.0).clamp(0.0, 1.0) as f32 };
            p.line_segment([pos2(vol.left(), cy), pos2(vol.right(), cy)], Stroke::new(3.0, Color32::from_white_alpha(50)));
            p.line_segment([pos2(vol.left(), cy), pos2(vol.left() + frac * vol.width(), cy)], Stroke::new(3.0, TEXT));
            if let Some(q) = vr.interact_pointer_pos()
                && (vr.dragged() || vr.clicked())
                    && let Some(pl) = self.player(content, main) {
                        pl.set_volume(((q.x - vol.left()) / vol.width()).clamp(0.0, 1.0) as f64 * 100.0);
                    }
            if vr.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            let pct = if s.muted { tr("Mute").to_string() } else { format!("{}%", s.volume.round()) };
            p.text(pos2(vol.right() + 6.0, cy), Align2::LEFT_CENTER, pct, FontId::monospace(10.0), TEXT_2);
        }
        // Fill the slot, cropping the black bars, or fit back
        let fs = Rect::from_center_size(pos2(bar.right() - max_w - fs_w / 2.0 - 2.0, cy), vec2(22.0, 22.0));
        let fr = ui.interact(fs, ui.scope_id().with(("mv_fs", id)), Sense::click());
        let filled = self.is_filled(content);
        icons::draw(p, if filled { Icon::ExitFullscreen } else { Icon::Fullscreen }, fs.center(), 13.0, if fr.hovered() { ACCENT } else { TEXT });
        if fr.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if fr.on_hover_text(fill_tip(filled)).clicked() {
            self.toggle_fill(content, main);
        }
        // Maximize this screen to occupy the entire player, or restore back to multi-view
        let is_max = self.maximized == Some(content);
        let mx = Rect::from_center_size(pos2(bar.right() - max_w / 2.0 - 2.0, cy), vec2(22.0, 22.0));
        let mr_max = ui.interact(mx, ui.scope_id().with(("mv_max_bar", id)), Sense::click());
        if is_max {
            p.rect_filled(mx, 5.0, theme::accent_alpha(40));
            p.rect_stroke(mx, 5.0, theme::accent_stroke(130), StrokeKind::Inside);
        } else if mr_max.hovered() {
            p.rect_filled(mx, 5.0, Color32::from_white_alpha(20));
        }
        draw_max_icon(p, mx.center(), is_max, if is_max || mr_max.hovered() { ACCENT } else { TEXT });
        if mr_max.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let max_tip = if is_max { tr("Restore (Esc)") } else { tr("Enlarge in the window") };
        if mr_max.on_hover_text(max_tip).clicked() {
            self.toggle_max(content, main);
        }
    }

    fn tool_list(&self, content: Content, floating: bool) -> Vec<(Tool, &'static str)> {
        let mut v = Vec::new();
        let fill = if self.is_filled(content) { Tool::Unfill } else { Tool::Fill };
        if self.maximized.is_some() {
            v.push((Tool::Restore, tr("Restore (Esc)")));
            v.push((fill, fill_tip(fill == Tool::Unfill)));
            v.push((Tool::Close, tr("Close video")));
            return v;
        }
        v.push((fill, fill_tip(fill == Tool::Unfill)));
        v.push((Tool::Max, tr("Enlarge in the window")));
        if floating {
            v.push((Tool::Dock, tr("Put back in the layout")));
        } else {
            if self.layout.can_add() {
                v.push((Tool::SplitH, tr("Split left / right")));
                v.push((Tool::SplitV, tr("Split top / bottom")));
            }
            v.push((Tool::Float, tr("Float as a small window")));
        }
        // Stops the video; the slot goes back to "add video".
        v.push((Tool::Close, tr("Close video")));
        v
    }

    fn handle_drag(&mut self, ctx: &egui::Context, p: &egui::Painter, grid: Rect, pointer: Option<Pos2>) {
        let Some(drag) = &mut self.drag else { return };
        let released = ctx.input(|i| !i.pointer.primary_down());
        let Some(q) = pointer.or_else(|| ctx.input(|i| i.pointer.interact_pos())) else {
            if released {
                self.drag = None;
            }
            return;
        };
        match drag {
            Drag::Divider(d) => {
                let ratio = match d.dir {
                    Dir::H => (q.x - d.area.left()) / d.area.width().max(1.0),
                    Dir::V => (q.y - d.area.top()) / d.area.height().max(1.0),
                };
                let split = d.split;
                self.layout.set_ratio(split, ratio);
                ctx.set_cursor_icon(if d.dir == Dir::H { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
            }
            Drag::Swap { from, start, moved } => {
                if (q - *start).length() > 6.0 {
                    *moved = true;
                }
                let from = *from;
                if *moved {
                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                    let (leaves, _) = self.layout.rects(grid);
                    if let Some((_, _, r)) = leaves.iter().find(|(id, _, r)| *id != from && r.contains(q)) {
                        p.rect_stroke(r.shrink(3.0), 3.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
                    }
                    if released
                        && let Some((to, _, _)) = leaves.iter().find(|(id, _, r)| *id != from && r.contains(q)) {
                            self.layout.swap(from, *to);
                        }
                }
            }
            Drag::MoveFloat { id, grab } => {
                let (id, grab) = (*id, *grab);
                if let Some(f) = self.layout.floats.iter().find(|f| f.id == id) {
                    let size = f.rect.size();
                    let min = q - grab;
                    let fx = (min.x - grid.left()) / grid.width().max(1.0);
                    let fy = (min.y - grid.top()) / grid.height().max(1.0);
                    self.layout.set_float_rect(id, Rect::from_min_size(pos2(fx, fy), size));
                }
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            Drag::ResizeFloat { id } => {
                let id = *id;
                if let Some(f) = self.layout.floats.iter().find(|f| f.id == id) {
                    let min = f.rect.min;
                    let fx = (q.x - grid.left()) / grid.width().max(1.0);
                    let fy = (q.y - grid.top()) / grid.height().max(1.0);
                    self.layout.set_float_rect(id, Rect::from_min_max(min, pos2(fx, fy)));
                }
                ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
            }
        }
        if released {
            self.drag = None;
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, p: &egui::Painter, stage: Rect, main: &Player, out: &mut Actions, frameless: bool) {
        let ctx = ui.ctx().clone();
        let band = Rect::from_min_size(stage.min, vec2(stage.width(), TOP_H));
        let _blocker = ui.interact(band, ui.scope_id().with("mv_bar"), Sense::click());
        p.rect_filled(band, 0.0, theme::panel());
        p.line_segment([band.left_bottom(), band.right_bottom()], Stroke::new(1.0, theme::line()));
        let cy = band.center().y;

        // Back to the library
        let back = Rect::from_min_size(pos2(band.left() + 8.0, cy - 13.0), vec2(74.0, 26.0));
        let br = ui.interact(back, ui.scope_id().with("mv_back"), Sense::click());
        let bc = if br.hovered() { ACCENT } else { theme::text() };
        let st = Stroke::new(1.8, bc);
        let bx = back.left() + 14.0;
        p.line_segment([pos2(bx + 4.0, cy - 6.0), pos2(bx - 2.0, cy)], st);
        p.line_segment([pos2(bx - 2.0, cy), pos2(bx + 4.0, cy + 6.0)], st);
        p.text(pos2(bx + 12.0, cy), Align2::LEFT_CENTER, tr("Library"), FontId::proportional(13.0), if br.hovered() { ACCENT } else { theme::text() });
        if br.clicked() {
            out.back = true;
        }

        // Presets or solid Apple Blue one-click restore pill when a single screen is maximized
        let mut x = back.right() + 12.0;
        if self.maximized.is_some() {
            let label = tr("Back to multi-view");
            let tw = p.layout_no_wrap(label.to_string(), FontId::proportional(12.0), Color32::WHITE).size().x;
            let pill = Rect::from_min_size(pos2(x, cy - 12.0), vec2(tw + 32.0, 24.0));
            let resp = ui.interact(pill, ui.scope_id().with("mv_restore_pill"), Sense::click());
            let bg = if resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.14) } else { ACCENT };
            p.rect_filled(pill, 12.0, bg);
            draw_max_icon(p, pos2(pill.left() + 14.0, cy), true, Color32::WHITE);
            p.text(pos2(pill.left() + 25.0, cy), Align2::LEFT_CENTER, label, FontId::proportional(12.0), Color32::WHITE);
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.on_hover_text(tr("Restore (Esc)")).clicked() {
                self.exit_max(main);
            }
            x = pill.right() + 10.0;
        } else {
            let widths: Vec<f32> = Preset::ALL
                .iter()
                .map(|pr| p.layout_no_wrap(pr.label().to_string(), FontId::proportional(12.0), TEXT).size().x + 16.0)
                .collect();
            let seg_w: f32 = widths.iter().sum::<f32>() + 2.0 * (Preset::ALL.len().saturating_sub(1) as f32) + 6.0;
            let seg = Rect::from_min_size(pos2(x, cy - 13.0), vec2(seg_w, 26.0));
            p.rect_filled(seg, 8.0, theme::surface());
            p.rect_stroke(seg, 8.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
            let mut sx = seg.left() + 3.0;
            for (preset, w) in Preset::ALL.into_iter().zip(widths) {
                let r = Rect::from_min_size(pos2(sx, seg.top() + 3.0), vec2(w, 20.0));
                let resp = ui.interact(r, ui.scope_id().with(("mv_preset", preset as u8)), Sense::click());
                if resp.hovered() {
                    p.rect_filled(r, 6.0, theme::tint(20));
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                p.text(r.center(), Align2::CENTER_CENTER, preset.label(), FontId::proportional(12.0), if resp.hovered() { theme::text() } else { theme::text_2() });
                if resp.clicked() {
                    self.apply_preset(preset, main);
                }
                sx = r.right() + 2.0;
            }
            x = seg.right() + 8.0;
        }

        // Right side: multi-view switch, divider, link switch, count
        let fg = theme::text();
        let mut rx = band.right() - if frameless { crate::app::WINDOW_CONTROLS_W } else { 14.0 };
        let (sw_left, off) = switch(ui, pos2(rx, cy), "mv_toggle", true, tr("Multi-view"), 1.0, fg);
        if off {
            out.exit = true;
        }
        rx = sw_left - 14.0;
        p.line_segment([pos2(rx, cy - 8.0), pos2(rx, cy + 8.0)], Stroke::new(1.0, theme::line()));
        rx -= 14.0;
        let (link_left, flip) = switch(ui, pos2(rx, cy), "mv_link", self.link, tr("Linked"), 1.0, fg);
        if flip {
            self.link = !self.link;
            out.osd = Some(if self.link { tr("Linked: play, pause and seeking apply to every video").into() } else { tr("Linked: off").into() });
        }
        rx = link_left - 16.0;
        let (bars_left, flip) = switch(ui, pos2(rx, cy), "mv_bars", !self.hide_bars, tr("Bars"), 1.0, fg);
        if flip {
            self.hide_bars = !self.hide_bars;
            out.osd = Some(if self.hide_bars { tr("Bars hidden: move the pointer to a video's bottom to show them").into() } else { tr("Bars shown").into() });
        }
        rx = bars_left - 16.0;
        let (sound_left, flip) = switch(ui, pos2(rx, cy), "mv_sound", self.focus_sound, tr("Focus sound"), 1.0, fg);
        if flip {
            self.set_focus_sound(!self.focus_sound, main);
            out.osd = Some(if self.focus_sound { tr("Focus sound: only the selected video has sound").into() } else { tr("Focus sound: off, every video has sound").into() });
        }
        rx = sound_left - 16.0;
        let count = tf("{} / {} videos", &[&self.video_count(main), &MAX_SLOTS]);
        if rx - 120.0 > x {
            p.text(pos2(rx, cy), Align2::RIGHT_CENTER, count, FontId::monospace(11.0), theme::text_3());
        }
        if frameless {
            crate::app::draw_frameless_window_controls(ui, stage, 1.0, fg);
        }
    }

    /// Floating one-click restore pill in frameless mode while a slot is maximized.
    fn floating_restore_pill(&mut self, ui: &mut egui::Ui, p: &egui::Painter, grid: Rect, main: &Player) {
        let label = tr("Back to multi-view");
        let tw = p.layout_no_wrap(label.to_string(), FontId::proportional(12.0), TEXT).size().x;
        let pill = Rect::from_min_size(pos2(grid.left() + 14.0, grid.top() + HEADER_H + 10.0), vec2(tw + 36.0, 28.0));
        let resp = ui.interact(pill, ui.scope_id().with("mv_float_restore"), Sense::click());
        let hot = resp.hovered();
        p.rect_filled(pill, 14.0, if hot { theme::accent_alpha(52) } else { theme::glass(222) });
        p.rect_stroke(pill, 14.0, if hot { theme::accent_stroke(150) } else { theme::glass_stroke() }, StrokeKind::Inside);
        draw_max_icon(p, pos2(pill.left() + 16.0, pill.center().y), true, ACCENT);
        p.text(pos2(pill.left() + 28.0, pill.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.0), if hot { ACCENT } else { TEXT });
        if hot {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.on_hover_text(tr("Restore (Esc)")).clicked() {
            self.exit_max(main);
        }
    }

    fn add_menu(&mut self, ui: &mut egui::Ui, playlist: &[(String, String)], out: &mut Actions) {
        let Some((slot, at)) = self.menu else { return };
        let ctx = ui.ctx().clone();
        let mut close = false;
        let area = egui::Area::new(ui.scope_id().with("mv_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .show(&ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme::panel())
                    .stroke(Stroke::new(0.5, theme::line()))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(4, 4))
                    .show(ui, |ui| {
                        // A fixed width: left alone it grows to the window's and slides off the click.
                        ui.set_width(MENU_W);
                        if menu_item(ui, tr("Open file…")) {
                            out.open_file_for = Some(slot);
                            close = true;
                        }
                        if !playlist.is_empty() {
                            ui.add_space(2.0);
                            ui.label(egui::RichText::new(tr("From the playlist")).size(11.0).color(theme::text_3()));
                            for (title, path) in playlist.iter().take(MENU_ITEMS) {
                                if menu_item(ui, title) {
                                    out.load = Some((slot, path.clone()));
                                    close = true;
                                }
                            }
                        }
                    });
            });
        let fresh = std::mem::take(&mut self.menu_fresh);
        let outside = !fresh
            && ctx.input(|i| i.pointer.any_click())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|q| !area.response.rect.contains(q));
        if close || outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.menu = None;
        }
    }
}

/// Playlist entries the add-video menu offers.
pub const MENU_ITEMS: usize = 10;

/// Width of the add-video menu.
const MENU_W: f32 = 220.0;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    SplitH,
    SplitV,
    Float,
    Dock,
    Close,
    Max,
    Restore,
    Fill,
    Unfill,
}

fn tool_button(ui: &mut egui::Ui, p: &egui::Painter, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, tool: Tool, tip: &str) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let hot = resp.hovered();
    p.rect_filled(r, 3.0, if hot { ACCENT } else { Color32::from_black_alpha(150) });
    let c = r.center();
    let st = Stroke::new(1.3, Color32::WHITE);
    let box_ = Rect::from_center_size(c, vec2(12.0, 9.0));
    match tool {
        Tool::SplitH => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.line_segment([pos2(c.x, box_.top()), pos2(c.x, box_.bottom())], st);
        }
        Tool::SplitV => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.line_segment([pos2(box_.left(), c.y), pos2(box_.right(), c.y)], st);
        }
        Tool::Float => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.rect_filled(Rect::from_min_size(pos2(c.x + 0.5, c.y - 0.5), vec2(5.0, 4.0)), 0.0, Color32::WHITE);
        }
        Tool::Dock => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.line_segment([pos2(c.x + 3.0, c.y - 2.5), pos2(c.x - 2.0, c.y + 2.5)], st);
            p.line_segment([pos2(c.x - 2.0, c.y + 2.5), pos2(c.x - 2.0, c.y - 0.5)], st);
            p.line_segment([pos2(c.x - 2.0, c.y + 2.5), pos2(c.x + 1.0, c.y + 2.5)], st);
        }
        Tool::Close => icons::draw(p, Icon::Close, c, 10.0, Color32::WHITE),
        Tool::Fill => icons::draw(p, Icon::Fullscreen, c, 11.0, Color32::WHITE),
        Tool::Unfill => icons::draw(p, Icon::ExitFullscreen, c, 11.0, Color32::WHITE),
        Tool::Max => draw_max_icon(p, c, false, Color32::WHITE),
        Tool::Restore => draw_max_icon(p, c, true, Color32::WHITE),
    }
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tip).clicked()
}

/// Icon for single-screen maximize (outer screen frame + diagonal expand)
/// or restore to multi-view (crisp 2×2 grid).
fn draw_max_icon(p: &egui::Painter, c: Pos2, restore: bool, color: Color32) {
    if restore {
        let s = 4.2;
        let g = 1.6;
        for (dx, dy) in [(-s - g * 0.5, -s - g * 0.5), (g * 0.5, -s - g * 0.5), (-s - g * 0.5, g * 0.5), (g * 0.5, g * 0.5)] {
            p.rect_filled(Rect::from_min_size(c + vec2(dx, dy), vec2(s, s)), 1.0, color);
        }
    } else {
        let st = Stroke::new(1.3, color);
        let box_ = Rect::from_center_size(c, vec2(12.0, 9.5));
        p.rect_stroke(box_, 1.5, st, StrokeKind::Middle);
        // Inner expand corner marks (top-right and bottom-left).
        let (tr_, bl) = (box_.right_top() + vec2(-2.2, 2.2), box_.left_bottom() + vec2(2.2, -2.2));
        p.line_segment([tr_, tr_ + vec2(-3.0, 0.0)], st);
        p.line_segment([tr_, tr_ + vec2(0.0, 2.8)], st);
        p.line_segment([bl, bl + vec2(3.0, 0.0)], st);
        p.line_segment([bl, bl + vec2(0.0, -2.8)], st);
    }
}

/// A labeled switch ending at `right_center`. Returns (left edge, clicked).
pub fn switch(ui: &mut egui::Ui, right_center: Pos2, id: &str, on: bool, label: &str, alpha: f32, text_color: Color32) -> (f32, bool) {
    let p = ui.painter();
    let track = Rect::from_min_size(pos2(right_center.x - 34.0, right_center.y - 9.0), vec2(34.0, 18.0));
    let lw = p.layout_no_wrap(label.to_string(), FontId::proportional(12.0), text_color).size().x;
    let all = Rect::from_min_max(pos2(track.left() - lw - 8.0, track.top() - 4.0), pos2(track.right(), track.bottom() + 4.0));
    let resp = ui.interact(all, ui.scope_id().with(id), Sense::click());
    let a = |c: Color32| c.gamma_multiply(alpha);
    p.rect_filled(track, 9.0, a(if on { theme::switch_on() } else { Color32::from_gray(0x55) }));
    let kx = if on { track.right() - 9.0 } else { track.left() + 9.0 };
    p.circle_filled(pos2(kx, track.center().y), 7.0, a(Color32::WHITE));
    p.text(pos2(track.left() - 8.0, track.center().y), Align2::RIGHT_CENTER, label, FontId::proportional(12.0), a(if resp.hovered() { ACCENT } else { text_color }));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    (all.left(), resp.clicked())
}

fn menu_item(ui: &mut egui::Ui, label: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, ACCENT);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let text = elide(ui.painter(), label, FontId::proportional(12.5), r.width() - 20.0);
    ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(12.5), if resp.hovered() { Color32::WHITE } else { theme::text() });
    resp.clicked()
}

/// The tooltip of the fill button.
fn fill_tip(filled: bool) -> &'static str {
    if filled { tr("Fit the whole video (double-click)") } else { tr("Fill the slot (double-click)") }
}
