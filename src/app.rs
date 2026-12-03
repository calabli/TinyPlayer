//! The player window: video surface, floating controls, OSD and empty state.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Rect, Sense, Stroke, StrokeKind,
    ViewportCommand, pos2, vec2,
};
use eframe::glow;

use crate::ab_loop::AbLoop;
use crate::audio_output::{DeviceVolumes, OutputDevice, OutputMonitor};
use crate::background;
use crate::crop_detect::CropDetect;
use crate::float_window;
use crate::history::Entry;
use crate::hover_thumbs::HoverThumbs;
use crate::icons::{self, Icon};
use crate::i18n::{tf, tr};
use crate::keep_awake::{KeepAwake, hold_for};
use crate::library_lock;
use crate::library_ui::{Action as LibAction, LibraryView, elide};
use crate::marks::{self, Marks};
use crate::media_keys::{Cmd as MediaCmd, MediaKeys};
use crate::scanner::{Msg as ScanMsg, Scanner};
use crate::mpv::{Event, RenderContext};
use crate::multiview::{self, MultiView};
use crate::player::Player;
use crate::quick_panel::{Crop, QuickPanel};
use crate::playlist::{self, LoopMode, Playlist};
use crate::session::{Resume, Tracker};
use crate::update::{self, Dialog, PollResult, Updater};
use crate::settings_panel::{self, PanelState};
use crate::theme::{self, ACCENT, TEXT, TEXT_2, TEXT_3};
use crate::video::{Panorama, VideoTarget};
use crate::view::{self, View, ZOOM_STEP};
use crate::vr;

mod update_dialog;
mod window;
mod picture;
mod lock;
mod input;
mod controls;
mod chrome;
mod sidebar;
mod multi;
mod panels;
use lock::*;
use controls::*;
use chrome::*;
use sidebar::*;
use picture::Panoramic;
use update_dialog::Updates;
use window::Pip;

const HIDE_AFTER: f64 = 2.0;
const OSD_SECS: f64 = 1.5;
/// The "continue from…" prompt disappears after this long.
const RESUME_PROMPT_SECS: f64 = 10.0;
const SIDEBAR_W: f32 = 280.0;
const SIDEBAR_HANDLE_W: f32 = 22.0;
pub(crate) const WINDOW_CONTROLS_W: f32 = 76.0;
/// Height reserved for the floating bottom control island + bottom margin.
const BAR_H: f32 = 80.0;
/// Below this width the floating control island hides optional buttons.
const WIDE_BAR: f32 = 680.0;
const AB_COLOR: Color32 = Color32::from_rgb(0xFF, 0xC1, 0x4D);
const BOOKMARK_COLOR: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x65);
const HOVER_THUMB_W: f32 = 200.0;
const PIP_MAX_SIDE: f32 = 400.0;
const PIP_MARGIN: f32 = 24.0;
/// Grab widths along the floating window's edges and in its corners.
const PIP_GRIP_EDGE: f32 = 6.0;
const PIP_GRIP_CORNER: f32 = 14.0;
/// A click on the video waits this long in case it's half of a double-click.
/// Matches egui's double-click window.
const CLICK_DELAY_SECS: f64 = 0.3;
/// How often interpolation re-checks the display's refresh rate.
const REFRESH_CHECK_SECS: f64 = 2.0;
/// Lets the app settle (and private mode be turned on) before going online.
const UPDATE_CHECK_DELAY_SECS: f64 = 5.0;
const NORMAL_MIN_SIZE: [f32; 2] = [480.0, 300.0];
const PIP_MIN_SIZE: [f32; 2] = [200.0, 120.0];
const OPENING_SECS: f64 = 3.0;
const EXIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Where things sit this frame, shared by the pieces `ui` draws.
#[derive(Clone, Copy)]
struct FrameLayout {
    full: Rect,
    stage: Rect,
    now: f64,
    pointer: Option<egui::Pos2>,
    frameless: bool,
    beside_sidebar: bool,
    show_side: bool,
    edge_handle: Rect,
}

type ProcAddr = Arc<dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void + Send + Sync>;

pub struct App {
    // Field order matters: the render context must drop before the player.
    render: Option<RenderContext>,
    video: Option<VideoTarget>,
    player: Option<Player>,
    error: Option<String>,
    get_proc_address: Option<ProcAddr>,
    pending_open: Vec<String>,
    last_activity: f64,
    /// (text, shown at, lifetime in seconds)
    osd: Option<(String, f64, f64)>,
    seek_preview: Option<f64>,
    shown_title: String,
    /// The window title last sent to the OS.
    window_title: String,
    tracker: Tracker,
    /// (saved position, time shown) while asking whether to resume.
    resume_prompt: Option<(f64, f64)>,
    settings_open: bool,
    settings_stats: Option<(i64, i64)>,
    panel: PanelState,
    recent: Vec<Entry>,
    recent_dirty: bool,
    playlist: Playlist,
    side: Sidebar,
    was_eof: bool,
    sleep: crate::sleep_timer::SleepTimer,
    speed_menu: bool,
    library: LibraryView,
    scanner: Scanner,
    /// Whether the playing file is favorited; None if it isn't in the library.
    current_fav: Option<bool>,
    /// Results of background folder scans: (playlist generation, playing file name, files).
    fill_tx: std::sync::mpsc::Sender<(u64, String, Vec<String>)>,
    fill_rx: std::sync::mpsc::Receiver<(u64, String, Vec<String>)>,
    quick: QuickPanel,
    /// Current mpv sub-margin-y (raised while the control bar shows).
    sub_margin: i32,
    instance_rx: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    /// Last normal (not fullscreen) window placement, saved on exit.
    window_place: Option<crate::WindowPlace>,
    ab: AbLoop,
    marks: Marks,
    view: View,
    /// Background work stays paused until this time, while a file opens.
    opening_until: f64,
    /// The idle page is the library, rather than the player's start page.
    show_library: bool,
    lock: LibraryLock,
    vr: Panoramic,
    /// The title bar is currently hidden.
    frameless: bool,
    /// When the video was clicked, while waiting to see if a second click follows.
    pending_click: Option<f64>,
    updates: Updates,
    crop_detect: CropDetect,
    last_refresh_check: f64,
    always_on_top: bool,
    pip: Pip,
    output_monitor: OutputMonitor,
    device_volumes: DeviceVolumes,
    output_device: Option<OutputDevice>,
    hover_thumbs: HoverThumbs,
    keep_awake: KeepAwake,
    media_keys: Option<MediaKeys>,
    /// Several videos in one window.
    multi: MultiView,
    /// Files dropped while in multi-view, placed by slot in flush_open.
    multi_drop: Vec<String>,
    /// A video the main player takes over from a multi-view slot: it carries
    /// on from this position (and pause state) once loaded.
    take_over: Option<(String, f64, bool)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<String>, listener: Option<std::net::TcpListener>) -> Self {
        let (player, error) = match Player::new() {
            Ok(p) => {
                let ctx = cc.egui_ctx.clone();
                p.mpv.set_wakeup(Box::new(move || ctx.request_repaint()));
                (Some(p), None)
            }
            Err(e) => (None, Some(e)),
        };
        crate::mac_open::set_wake(cc.egui_ctx.clone());
        // Files handed over by later launches (single instance).
        let instance_rx = listener.map(|l| {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = cc.egui_ctx.clone();
            crate::single_instance::serve(l, tx, move || ctx.request_repaint());
            rx
        });
        let tracker = Tracker::new();
        let device_volumes = DeviceVolumes::new(tracker.store.as_ref().map(|s| s.device_volumes()).unwrap_or_default());
        let library_lock = tracker.store.as_ref().and_then(|s| s.get_value(library_lock::SETTING)).filter(|v| !v.is_empty());
        crate::i18n::set_language(&tracker.settings.language);
        let system = theme::os_theme(cc.egui_ctx.input(|i| i.raw.system_theme));
        let light = theme::wants_light(&tracker.settings.theme, system);
        theme::apply(&cc.egui_ctx, light);
        // A further window would delete an update the first one has downloaded.
        if !crate::single_instance::is_extra() {
            update::clean_up();
        }
        let (fill_tx, fill_rx) = std::sync::mpsc::channel();
        // Pick up new/changed files in watched folders on every start. Nothing
        // starts before the first frame, which knows if a video is opening.
        background::set_playing(true);
        let scanner = Scanner::spawn(cc.egui_ctx.clone());
        // The first window does this; two scanning at once would only repeat it.
        if !crate::single_instance::is_extra() {
            scanner.scan();
        }
        let playlist = Playlist::new(tracker.settings.loop_mode, tracker.settings.shuffle);
        let hover_thumbs = HoverThumbs::spawn(cc.egui_ctx.clone(), crate::history::data_dir());
        let media_keys = MediaKeys::new(cc);
        if let Some(p) = &player {
            p.apply_settings(&tracker.settings);
        }
        Self {
            render: None,
            video: None,
            player,
            error,
            get_proc_address: cc.get_proc_address.clone(),
            pending_open: files,
            last_activity: 0.0,
            osd: None,
            seek_preview: None,
            shown_title: String::new(),
            window_title: "TinyPlayer".into(),
            tracker,
            resume_prompt: None,
            settings_open: false,
            settings_stats: None,
            panel: PanelState::default(),
            recent: Vec::new(),
            recent_dirty: true,
            playlist,
            side: Sidebar::default(),
            was_eof: false,
            sleep: Default::default(),
            speed_menu: false,
            library: LibraryView::new(),
            scanner,
            current_fav: None,
            fill_tx,
            fill_rx,
            quick: QuickPanel::default(),
            sub_margin: 22,
            instance_rx,
            window_place: None,
            ab: AbLoop::default(),
            marks: Marks::default(),
            view: View::default(),
            opening_until: 0.0,
            show_library: false,
            lock: LibraryLock { password: library_lock, unlocked: false, dialog: None },
            vr: Panoramic::default(),
            frameless: false,
            pending_click: None,
            updates: Updates {
                checker: Updater::new(),
                dialog: false,
                // The first window checks; a further one doesn't ask GitHub again.
                check_done: crate::single_instance::is_extra(),
                check_manual: false,
            },
            crop_detect: CropDetect::new(),
            last_refresh_check: 0.0,
            always_on_top: false,
            pip: Pip { on: false, restore: None, side: PIP_MAX_SIDE, resize: None },
            output_monitor: OutputMonitor::start(cc.egui_ctx.clone()),
            device_volumes,
            output_device: None,
            hover_thumbs,
            keep_awake: KeepAwake::new(),
            media_keys,
            multi: MultiView::default(),
            multi_drop: Vec::new(),
            take_over: None,
        }
    }

    /// Creates the GL objects on the first frame, when the context is current.
    fn ensure_gl(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.render.is_some() || self.error.is_some() {
            return;
        }
        let (Some(player), Some(gl), Some(gpa)) =
            (&self.player, frame.gl().cloned(), self.get_proc_address.clone())
        else {
            self.error = Some("OpenGL context unavailable".into());
            return;
        };
        let repaint = ctx.clone();
        match RenderContext::new(&player.mpv, gpa, Box::new(move || repaint.request_repaint())) {
            Ok(r) => self.render = Some(r),
            Err(e) => {
                self.error = Some(e);
                return;
            }
        }
        match VideoTarget::new(&gl, frame) {
            Ok(v) => self.video = Some(v),
            Err(e) => self.error = Some(e),
        }
    }

    fn show_osd(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let now = ctx.input(|i| i.time);
        self.osd = Some((text.into(), now, OSD_SECS));
    }

    /// Follows the setting, and the OS while the setting says "system".
    fn sync_theme(&mut self, ctx: &egui::Context) {
        let system = theme::os_theme(ctx.input(|i| i.raw.system_theme));
        let light = theme::wants_light(&self.tracker.settings.theme, system);
        if light != theme::is_light() {
            theme::set_light(ctx, light);
        }
        let playing = self.multi.on || self.player.as_ref().is_some_and(|p| !p.state.idle);
        theme::sync_window_theme(ctx, !light || playing);
    }

    /// Writes any device volume that's due. `force` skips the wait.
    fn save_device_volume(&mut self, now: f64, force: bool) {
        if let (Some((id, device)), Some(store)) = (self.device_volumes.take_unsaved(now, force), &self.tracker.store) {
            store.set_device_volume(&id, &device);
        }
    }

    /// Switches to the volume of the output device in use, and keeps that
    /// device's volume up to date.
    fn sync_device_volume(&mut self, ctx: &egui::Context) {
        let Some(volume) = self.player.as_ref().map(|p| p.state.volume) else { return };
        let now = ctx.input(|i| i.time);
        if let Some(device) = self.output_monitor.take_change() {
            self.output_device = Some(device);
        }
        let wanted = self.output_device.clone().filter(|_| self.tracker.settings.device_volume);
        let mut osd = None;
        if self.device_volumes.current() != wanted.as_ref().map(|d| d.id.as_str()) {
            self.save_device_volume(now, true);
            let first = self.device_volumes.current().is_none();
            match &wanted {
                Some(device) => {
                    let target = self.device_volumes.switch_to(device, volume, now);
                    if let (Some(v), Some(player)) = (target, &self.player) {
                        player.restore_volume(v);
                    }
                    if !first {
                        osd = Some(format!("{}  VOLUME  {}%", device.name, target.unwrap_or(volume).round()));
                    }
                }
                None => self.device_volumes.leave(),
            }
        }
        self.device_volumes.observe(volume, now);
        self.save_device_volume(now, false);
        if self.device_volumes.pending() {
            ctx.request_repaint_after_secs(0.5);
        }
        if let Some(text) = osd {
            self.show_osd(ctx, text);
        }
    }

    /// A volume changed on the settings page.
    fn set_device_volume(&mut self, ctx: &egui::Context, id: &str, volume: f64) {
        let now = ctx.input(|i| i.time);
        let Some((device, current)) = self.device_volumes.set(id, volume, now) else { return };
        if let Some(store) = &self.tracker.store {
            store.set_device_volume(id, &device);
        }
        if let (true, Some(player)) = (current, &self.player) {
            player.set_volume(device.volume);
        }
    }

    fn press_ab(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        self.ab.press(player.state.position);
        player.set_ab_loop(self.ab);
        // B is set at or behind the playhead, so mpv would never reach it.
        if let (Some(a), Some(_)) = (self.ab.a, self.ab.b) {
            player.seek_to(a, true);
        }
        let text = match (self.ab.a, self.ab.b) {
            (Some(a), None) => format!("A  {}", fmt_time(a)),
            (Some(a), Some(b)) => tf("A-B loop  {} – {}", &[&fmt_time(a), &fmt_time(b)]),
            _ => tr("A-B loop cleared").to_string(),
        };
        self.show_osd(ctx, text);
    }

    fn jump_chapter(&mut self, ctx: &egui::Context, forward: bool) {
        let Some(player) = &self.player else { return };
        if self.marks.chapters.is_empty() {
            self.show_osd(ctx, tr("No chapters in this file"));
            return;
        }
        let pos = player.state.position;
        let target = if forward { self.marks.next_chapter(pos) } else { self.marks.prev_chapter(pos) };
        let Some(i) = target else {
            self.show_osd(ctx, if forward { tr("Last chapter") } else { tr("First chapter") });
            return;
        };
        let chapter = &self.marks.chapters[i];
        player.seek_to(chapter.time, true);
        let text = format!("{} / {}  {}", i + 1, self.marks.chapters.len(), chapter.title);
        self.show_osd(ctx, text);
    }

    fn add_bookmark(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        let (pos, path) = (player.state.position, player.state.path.clone());
        let Some(key) = self.marks.key.clone() else {
            self.show_osd(ctx, tr("Bookmarks need a local file"));
            return;
        };
        if self.tracker.incognito {
            self.show_osd(ctx, tr("Bookmarks aren't saved in private mode"));
            return;
        }
        if self.marks.has_bookmark_near(pos) {
            self.show_osd(ctx, tr("Already bookmarked here"));
            return;
        }
        let Some(store) = &self.tracker.store else { return };
        let label = self.marks.chapter_at(pos).map_or("", |i| self.marks.chapters[i].title.as_str());
        store.add_bookmark(&key, &path, pos, label);
        self.marks.bookmarks = store.bookmarks(&key);
        self.show_osd(ctx, tf("Bookmarked  {}", &[&fmt_time(pos)]));
    }

    /// Replaces the queue with whatever was opened/dropped and starts playing
    /// right away. The rest of the folder is scanned on a background thread
    /// and merged into the queue when ready, so opening never waits on disk.
    fn flush_open(&mut self, ctx: &egui::Context) {
        if !self.multi_drop.is_empty() {
            let files = std::mem::take(&mut self.multi_drop);
            self.drop_into_multi(ctx, files);
        }
        if !self.pending_open.is_empty() {
            self.opening_until = ctx.input(|i| i.time) + OPENING_SECS;
        }
        if self.pending_open.is_empty() {
            return;
        }
        let paths: Vec<String> = std::mem::take(&mut self.pending_open);
        let fill = self.tracker.settings.fill_folder;
        if let Some(i) = self.playlist.set_files(&paths, fill) {
            self.play_index(i);
        }
        if let Some((generation, dir, name)) = self.playlist.take_pending_fill() {
            let tx = self.fill_tx.clone();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("folder-fill".into())
                .spawn(move || {
                    let files = playlist::scan_dir(&dir);
                    let _ = tx.send((generation, name, files));
                    ctx.request_repaint();
                })
                .ok();
        }
    }

    /// Queues exactly `paths` (no folder auto-fill) and starts the first.
    fn play_all(&mut self, paths: &[String]) {
        if let Some(i) = self.playlist.set_files(paths, false) {
            self.play_index(i);
        }
    }

    /// Ctrl+D / the player's star: favorite the current file.
    fn toggle_favorite(&mut self, ctx: &egui::Context) {
        let Some(path) = self.player.as_ref().map(|p| p.state.path.clone()) else { return };
        match self.library.toggle_favorite_path(&path) {
            Some(on) => {
                self.current_fav = Some(on);
                self.show_osd(ctx, if on { tr("★ Added to favorites") } else { tr("Removed from favorites") });
            }
            None => self.show_osd(ctx, tr("Only library videos can be favorited")),
        }
    }

    fn play_index(&mut self, i: usize) {
        if let (Some(player), Some(item)) = (&self.player, self.playlist.items.get(i)) {
            player.open(&item.path);
            self.playlist.select(i);
            self.side.scroll_to_current = true;
        }
    }

    fn play_next(&mut self, ctx: &egui::Context) {
        match self.playlist.next(false) {
            Some(i) => self.play_index(i),
            None => self.show_osd(ctx, "LAST ITEM"),
        }
    }

    fn play_prev(&mut self, ctx: &egui::Context) {
        match self.playlist.prev() {
            Some(i) => self.play_index(i),
            None => self.show_osd(ctx, "FIRST ITEM"),
        }
    }

    /// Called when the current file reaches its end.
    fn on_eof(&mut self) {
        let cur = self.playlist.current;
        match self.playlist.next(true) {
            Some(i) if Some(i) == cur => {
                // Repeat one: rewind instead of reloading.
                if let Some(p) = &self.player {
                    p.seek_to(0.0, true);
                    p.mpv.set_flag("pause", false);
                }
            }
            Some(i) => self.play_index(i),
            None => {}
        }
    }

    /// Keeps loop/shuffle on the queue in sync with saved settings.
    fn sync_playlist_settings(&mut self) {
        let s = &self.tracker.settings;
        self.playlist.loop_mode = s.loop_mode;
        if self.playlist.shuffle() != s.shuffle {
            self.playlist.set_shuffle(s.shuffle);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.sync_theme(&ctx);
        self.ensure_gl(&ctx, frame);
        // Expire it here, not only where it's drawn: frameless playback hides
        // it, and a stale one would still take Enter (resume) from full screen.
        let now = ctx.input(|i| i.time);
        if self.resume_prompt.is_some_and(|(_, at)| now - at > RESUME_PROMPT_SECS) {
            self.resume_prompt = None;
        }
        let was_pip = self.pip.on;
        self.handle_input(&ctx);
        self.sync_window_frame(&ctx);
        self.library.hide_history = self.tracker.incognito;
        self.sync_vr(&ctx);
        self.sync_device_volume(&ctx);
        self.flush_open(&ctx);

        let full = ctx.content_rect();
        self.remember_window_place(&ctx, was_pip);
        let painter = ui.painter().clone();
        let playing = self.player.as_ref().is_some_and(|p| !p.state.idle);
        painter.rect_filled(full, 0.0, if playing { Color32::BLACK } else { theme::bg() });
        // The playlist sidebar floats over the video (the video never resizes);
        // only the chrome (bars, OSD, prompts) moves aside to stay visible.
        let frameless = self.frameless && !self.pip.on;
        let (now, pointer) = ctx.input(|i| (i.time, i.pointer.hover_pos()));
        let max_side_w = SIDEBAR_W.min(full.width() * 0.5);
        let edge_handle = edge_handle_rect(full);
        let beside_sidebar = pointer.is_some_and(|p| {
            edge_handle.contains(p)
                || (self.side.rect.is_positive()
                    && (self.side.rect.contains(p)
                        || edge_handle.translate(vec2(self.side.rect.left() - full.right(), 0.0)).contains(p)))
        });
        let side_left = self.side.reveal_until - now;
        let show_side = self.side.open
            && (!frameless || beside_sidebar || self.side.drag_from.is_some() || side_left > 0.0);
        if frameless && show_side && side_left > 0.0 {
            ctx.request_repaint_after_secs(side_left as f32);
        }
        let side_t = ctx.animate_bool_with_time(ui.scope_id().with("sidebar"), show_side, 0.18);
        let side_w = (SIDEBAR_W * side_t).min(max_side_w).round();
        let stage = Rect::from_min_max(full.min, pos2(full.right() - side_w, full.bottom()));
        let lay = FrameLayout { full, stage, now, pointer, frameless, beside_sidebar, show_side, edge_handle };

        if let Some(err) = &self.error {
            draw_error(&painter, full, err);
            return;
        }
        let Some(player) = &self.player else { return };
        let s = player.state.clone();
        // A file takes a moment to load, and the player reads as idle until then.
        let opening = ctx.input(|i| i.time) < self.opening_until;
        let multi_active = self.multi.on && self.multi.video_count(player) > 0;
        background::set_playing(!s.idle || multi_active || opening || !self.pending_open.is_empty());

        self.sync_window_title(&ctx, &s);

        let surface = self.video_surface(ui, &s, full);
        // Multi-view lays several videos out; the main one goes in its slot,
        // which shows "add video" while the main player has nothing open.
        let multi = self.multi.on;
        let video_rect = if multi {
            self.multi.main_rect(stage, frameless).unwrap_or(Rect::NOTHING)
        } else {
            full
        };
        let main_texture = self.paint_video(&ctx, frame, &painter, full, video_rect, &s);
        if multi {
            self.show_multi(ui, frame, stage, main_texture, frameless);
        }
        // Panes closed by turning multi-view off (by key or by the bar above)
        // stop and free here, in the same frame.
        self.multi.reap(frame.gl().map(|g| g.as_ref()));
        if self.pip.on && !s.idle {
            let aspect = if s.width > 0 && s.height > 0 { s.width as f32 / s.height as f32 } else { 0.0 };
            self.pip_resize_grips(ui, full, aspect);
        }
        if self.pip.on && (s.idle || surface.double_clicked()) {
            self.toggle_pip(&ctx);
        } else if surface.double_clicked() && !s.idle && !multi {
            let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fs));
        }
        self.handle_video_click(&ctx, &surface, stage, s.idle);

        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let mut window_controls_alpha = 0.0;

        if s.idle {
            self.quick.close();
        }
        if multi {
            // Multi-view draws its own bar and per-slot controls.
            self.quick.close();
            self.side.open = false;
            let mv_idle_in = HIDE_AFTER - (now - self.last_activity);
            let mv_show = mv_idle_in > 0.0 || pointer.is_some_and(|q| q.y < stage.top() + 50.0);
            let mv_tb_alpha = ctx.animate_bool_with_time(ui.scope_id().with("mv_titlebar"), mv_show, 0.15);
            crate::mac_open::set_titlebar_alpha(mv_tb_alpha, true);
            if mv_idle_in > 0.0 {
                ctx.request_repaint_after_secs(mv_idle_in as f32);
            }
        } else if s.idle && self.show_library && !self.library_locked() && self.library.has_folders() {
            crate::mac_open::set_titlebar_alpha(1.0, false);
            self.library.lockable = self.lock.password.is_some();
            match self.library.show(ui, stage) {
                LibAction::Play(path) => self.pending_open.push(path),
                LibAction::PlayAll(paths) => self.play_all(&paths),
                LibAction::AddFolder => self.add_folder_dialog(),
                LibAction::OpenFile => self.open_dialog(),
                LibAction::Settings => self.settings_open = true,
                LibAction::Home => self.show_library = false,
                LibAction::Lock => {
                    self.lock.unlocked = false;
                    self.show_library = false;
                }
                LibAction::None => {}
            }
        } else if s.idle {
            crate::mac_open::set_titlebar_alpha(1.0, false);
            let hide = self.tracker.incognito || self.library_locked();
            let recent = if hide { &[][..] } else { &self.recent };
            match draw_empty_state(ui, stage, recent, self.library.has_folders()) {
                EmptyAction::Open => self.open_dialog(),
                EmptyAction::AddFolder => self.add_folder_dialog(),
                EmptyAction::Library => self.open_library(),
                EmptyAction::Recent(path) => self.pending_open.push(path),
                EmptyAction::Settings => self.settings_open = true,
                EmptyAction::None => {}
            }
        } else {
            window_controls_alpha = self.draw_playback(ui, &painter, &lay, &s, surface.hovered());
        }

        self.draw_osd_layer(&ctx, &painter, stage);

        if side_w > 0.5 {
            let side = Rect::from_min_max(pos2(stage.right(), full.top()), full.max);
            self.draw_sidebar(ui, side, side_t);
        } else {
            self.side.rect = Rect::NOTHING;
        }
        // On the video, left of the playlist: over the playlist they'd sit on
        // its loop and shuffle buttons.
        if window_controls_alpha > 0.0 {
            draw_frameless_window_controls(ui, stage, window_controls_alpha, TEXT);
        }

        if hovering_files && !multi {
            let r = full.shrink(12.0);
            painter.rect_filled(full, 0.0, theme::scrim(150));
            icons::corner_brackets(&painter, r, 24.0, Stroke::new(1.5, ACCENT));
            painter.text(full.center(), Align2::CENTER_CENTER, tr("Drop to play"), FontId::proportional(16.0), TEXT);
        }

        if self.settings_open {
            self.show_settings(ui, full);
        } else {
            self.settings_stats = None;
        }

        self.lock_dialogs(&ctx, ui.scope_id().with("lock_dialog"));

        // Never in front of a video, unless the viewer asked just now.
        let quiet = s.idle || self.settings_open;
        if self.updates.dialog && quiet {
            self.draw_update_dialog(ui, full);
        }
    }

    /// Runs on every wakeup, even while the window is minimized, so progress
    /// and play counts stay accurate during background playback.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.library.poll_background(ctx);
        self.multi.pump();
        let Some(player) = &mut self.player else { return };
        let now = ctx.input(|i| i.time);
        for ev in player.pump() {
            match ev {
                Event::FileLoaded => {
                    self.resume_prompt = None;
                    self.current_fav = self.library.is_favorite_path(&player.state.path);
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
                    if let Some((_, pos, paused)) = taken {
                        // Taken over from a multi-view slot: it just carries on.
                        player.seek_to(pos, true);
                        player.mpv.set_flag("pause", paused);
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
                Event::EndFile => {
                    self.tracker.finish();
                    self.recent_dirty = true;
                    // Progress and play counts shown on cards may have changed.
                    self.library.mark_dirty();
                }
                _ => {}
            }
        }
        let opened = crate::mac_open::take();
        if !opened.is_empty() {
            if self.tracker.settings.multi_window && !player.state.idle {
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
        if self.library.take_rescan() {
            self.scanner.scan();
        }
        while let Ok(msg) = self.scanner.rx.try_recv() {
            match msg {
                ScanMsg::Changed => self.library.mark_dirty(),
                ScanMsg::Scanning(found) => self.library.scanned(found),
                ScanMsg::Probing(done, total) => self.library.probed(done, total),
                ScanMsg::Idle => self.library.scan_finished(),
            }
        }
        self.hover_thumbs.receive(ctx);
        if now - self.last_refresh_check > REFRESH_CHECK_SECS {
            self.last_refresh_check = now;
            player.sync_refresh();
        }
        self.tracker.tick(&player.state);
        let st = &player.state;
        let (awake_playing, awake_video) = if self.multi.on {
            self.multi.playback_state(player)
        } else {
            (!st.idle && !st.paused && !st.eof, st.width > 0)
        };
        self.keep_awake.set(hold_for(awake_playing, awake_video));
        if let Some(keys) = &mut self.media_keys {
            keys.publish(st, self.tracker.incognito);
        }
        let eof = player.state.eof && !player.state.idle;
        let eof_edge = eof && !self.was_eof;
        self.was_eof = eof;
        let idle = player.state.idle;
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
        if idle && self.recent_dirty {
            self.recent = self.tracker.recent(5);
            self.recent_dirty = false;
        }
        self.auto_update_check(ctx, now);
        if let Some(event) = self.updates.checker.poll(ctx) {
            self.on_update_event(ctx, event);
        }
        while let Ok((path, area)) = self.crop_detect.rx.try_recv() {
            self.on_crop_detected(ctx, &path, area);
        }
        let media: Vec<MediaCmd> = self.media_keys.as_ref().map_or(Vec::new(), |k| k.rx.try_iter().collect());
        for cmd in media {
            self.handle_media_key(ctx, cmd);
        }
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        self.library.flush_moves();
        self.tracker.flush_settings();
        // Only the first window's place is kept; the others open beside it.
        if let (Some(place), Some(store)) = (self.window_place, &self.tracker.store)
            && !crate::single_instance::is_extra()
            && self.tracker.settings.remember_window
        {
            store.set_value("window", &place.encode());
        }
        self.save_device_volume(0.0, true);
        if self.updates.checker.install_on_exit
            && let Some(prepared) = self.updates.checker.take_prepared() {
                update::install(&prepared, false);
            }
        // Everything that might still be running stops here. Should something
        // hang, the watchdog ends the process anyway.
        std::thread::spawn(|| {
            std::thread::sleep(EXIT_TIMEOUT);
            std::process::exit(0);
        });
        update::stop_all();
        // A further window's frames folder is its own; the first one's is reused.
        if crate::single_instance::is_extra() {
            let _ = std::fs::remove_dir_all(crate::history::data_dir().join(format!("preview-tmp{}", crate::single_instance::work_tag())));
        }
        self.library.shut_down(&egui::Context::default());
        self.scanner.quit();
        self.tracker.shutdown();
        self.multi.shut_down(gl);
        if let (Some(v), Some(gl)) = (self.video.take(), gl) {
            v.destroy(gl);
        }
        self.render = None;
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }
}

pub(crate) fn draw_frameless_window_controls(ui: &mut egui::Ui, stage: Rect, alpha: f32, base_color: Color32) {
    let y = stage.top() + 20.0;
    let button = |ui: &mut egui::Ui, offset: f32, id: &str, tip: &str| {
        let r = Rect::from_center_size(pos2(stage.right() - offset, y), vec2(28.0, 28.0));
        let resp = ui.interact(r, ui.scope_id().with(id), Sense::click()).on_hover_text(tip);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let color = if resp.hovered() { ACCENT } else { base_color };
        (resp, color.gamma_multiply(alpha))
    };
    let (minimize, color) = button(ui, 54.0, "minimize_window", tr("Minimize window"));
    let c = minimize.rect.center();
    ui.painter().line_segment([c - vec2(6.0, 0.0), c + vec2(6.0, 0.0)], Stroke::new(1.5, color));
    if minimize.clicked() {
        float_window::minimize(ui.ctx());
    }

    let (close, color) = button(ui, 22.0, "close_window", tr("Close window"));
    icons::draw(ui.painter(), Icon::Close, close.rect.center(), 14.0, color);
    if close.clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

pub fn fmt_time(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t % 3600 / 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::window::{pip_fit, pip_size};

    #[test]
    fn frameless_controls_reveal_only_at_their_edges() {
        let stage = Rect::from_min_size(pos2(10.0, 20.0), vec2(800.0, 450.0));
        assert_eq!(playback_edges(stage, None, false), (false, false));
        assert_eq!(playback_edges(stage, Some(stage.center()), false), (false, false));
        assert_eq!(playback_edges(stage, Some(stage.center_top()), false), (true, false));
        assert_eq!(playback_edges(stage, Some(stage.center_bottom()), false), (false, true));
        assert_eq!(playback_edges(stage, Some(stage.right_bottom() + vec2(10.0, 0.0)), false), (false, false));
        let prompt = stage.center_bottom() - vec2(0.0, BAR_H + 50.0);
        assert_eq!(playback_edges(stage, Some(prompt), false), (false, false));
        assert_eq!(playback_edges(stage, Some(prompt), true), (false, true));
    }

    #[test]
    fn pip_size_keeps_the_video_shape() {
        assert_eq!(pip_size(1920, 1080, PIP_MAX_SIDE), vec2(400.0, 225.0));
        assert_eq!(pip_size(1080, 1920, PIP_MAX_SIDE), vec2(225.0, 400.0));
    }

    #[test]
    fn a_big_floating_window_reopens_inside_the_screen() {
        let monitor = vec2(1800.0, 1169.0);
        assert_eq!(pip_fit(vec2(400.0, 225.0), monitor), vec2(400.0, 225.0));
        assert_eq!(pip_fit(vec2(1800.0, 1013.0), monitor), vec2(1752.0, 986.0));
    }

    #[test]
    fn pip_size_has_a_default_and_a_floor() {
        assert_eq!(pip_size(0, 0, PIP_MAX_SIDE), vec2(400.0, 225.0));
        assert_eq!(pip_size(4000, 100, PIP_MAX_SIDE), vec2(400.0, 120.0));
    }

    #[test]
    fn clamp_inside_centers_when_item_is_wider_than_track() {
        assert_eq!(clamp_inside(50.0, 20.0, 80.0), 50.0);
        assert_eq!(clamp_inside(5.0, 20.0, 80.0), 20.0);
        assert_eq!(clamp_inside(120.0, 20.0, 80.0), 80.0);
        // When lo > hi (e.g. a long chapter title over a narrow bar), it must not panic.
        assert_eq!(clamp_inside(10.0, 90.0, 10.0), 50.0);
    }
}
