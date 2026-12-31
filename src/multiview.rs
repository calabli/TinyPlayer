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
use crate::mpv::RenderContext;
use crate::player::{Player, Signal};
use crate::session::{Resume, Tracker};
use crate::split_layout::{Content, Dir, Divider, Layout, MAX_SLOTS, Preset};
use crate::library_ui::elide;
use crate::theme::{self, ACCENT, TEXT, TEXT_2, TEXT_3};
use crate::video::VideoTarget;

mod pane;
mod slots;
mod keys;
mod draw;
mod slot_chrome;
mod drag;
mod top_bar;
use pane::*;
use slot_chrome::*;
use drag::*;
pub use top_bar::MENU_ITEMS;
pub use top_bar::{switch, switch_width};

/// Height of the multi-view bar at the top of the window.
const TOP_H: f32 = 40.0;
const MINI_H: f32 = 30.0;
const HEADER_H: f32 = 26.0;
/// New panes start quieter: several soundtracks add up.
const PANE_VOLUME: f64 = 50.0;

type ProcAddr = Arc<dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void + Send + Sync>;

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

    // ---- Drawing -------------------------------------------------------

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

}

