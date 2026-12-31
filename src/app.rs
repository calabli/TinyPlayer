//! The player window: video surface, floating controls, OSD and empty state.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Rect, Sense, Stroke, StrokeKind,
    ViewportCommand, pos2, vec2,
};
use eframe::glow;

use crate::audio_output::DeviceVolumes;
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
use crate::mpv::RenderContext;
use crate::multiview::{self, MultiView};
use crate::player::{Player, Signal};
use crate::quick_panel::{Crop, QuickPanel};
use crate::playlist::{self, LoopMode, Playlist};
use crate::screens;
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
mod top_bar;
mod sidebar;
mod playlist_metadata;
mod multi;
mod recycle;
mod panels;
mod events;
mod drop;
mod now_playing;
mod opening;
mod audio;
use now_playing::{NextStart, NowPlaying, StartFrom};
use opening::Opening;
use audio::AudioOutputs;
use lock::*;
use controls::*;
use chrome::*;
use sidebar::*;
use picture::Panoramic;
use update_dialog::Updates;
use panels::SettingsOverlay;
use window::NativeWindow;

const HIDE_AFTER: f64 = 2.0;
const OSD_SECS: f64 = 1.5;
/// How long the start says that nothing can be saved this time.
const STORE_FAILED_SECS: f64 = 8.0;
/// When the database was too busy to take something the viewer asked for.
const NOT_SAVED: &str = "Couldn't save that. Try again in a moment.";
/// How many videos "Continue watching" shows, and how far back it looks for
/// ones that are still there.
const RECENT_SHOWN: usize = 5;
const RECENT_LOOKED_AT: usize = 500;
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
const REPLAY_COLOR: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x8A);
/// Height of the hills over the parts watched again and again: at rest, below
/// the subtitles the control bar lifts, and with the pointer on the seek bar.
const REPLAY_H: f32 = 10.0;
const REPLAY_HOT_H: f32 = 24.0;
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
    side_t: f32,
}

type ProcAddr = Arc<dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void + Send + Sync>;

type FolderScan = (u64, String, std::io::Result<Vec<String>>);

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
    /// Had focus last frame; gaining it rereads settings other windows share.
    focused: bool,
    shown_title: String,
    window: NativeWindow,
    settings_overlay: SettingsOverlay,
    tracker: Tracker,
    recent: Vec<Entry>,
    recent_dirty: bool,
    /// The next `recent`, while a thread checks which files are still there.
    recent_rx: Option<std::sync::mpsc::Receiver<Vec<Entry>>>,
    playlist: Playlist,
    side: Sidebar,
    was_eof: bool,
    was_paused: bool,
    deferred_eof: Option<u64>,
    sleep: crate::sleep_timer::SleepTimer,
    speed_menu: bool,
    library: LibraryView,
    scanner: Scanner,
    bin: recycle::Bin,
    /// Results of background folder scans: (playlist generation, playing file name, files).
    fill_tx: std::sync::mpsc::Sender<FolderScan>,
    fill_rx: std::sync::mpsc::Receiver<FolderScan>,
    opening: Opening,
    quick: QuickPanel,
    /// Current mpv sub-margin-y (raised while the control bar shows).
    sub_margin: i32,
    instance_rx: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    /// Background work stays paused until this time, while a file opens.
    opening_until: f64,
    /// The idle page is the library, rather than the player's start page.
    show_library: bool,
    lock: LibraryLock,
    vr: Panoramic,
    /// When the video was clicked, while waiting to see if a second click follows.
    pending_click: Option<f64>,
    updates: Updates,
    crop_detect: CropDetect,
    last_refresh_check: f64,
    hover_thumbs: HoverThumbs,
    keep_awake: KeepAwake,
    media_keys: Option<MediaKeys>,
    /// Several videos in one window.
    multi: MultiView,
    /// Files dropped while in multi-view, placed by slot in flush_open.
    multi_drop: Vec<String>,
    /// State of the file that's playing; opening another starts it over.
    now: NowPlaying,
    /// Where the next file to load starts, ahead of the resume setting.
    next_start: Option<NextStart>,
    audio: AudioOutputs,
}

impl App {
    /// `reopened` is the file an update restart left to reopen, already in
    /// `files`: it resumes without asking.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        files: Vec<String>,
        reopened: Option<String>,
        listener: Option<std::net::TcpListener>,
    ) -> Self {
        let (player, error) = match Player::new() {
            Ok(p) => {
                let ctx = cc.egui_ctx.clone();
                p.mpv.set_wakeup(Box::new(move || ctx.request_repaint()));
                (Some(p), None)
            }
            Err(e) => (None, Some(e)),
        };
        crate::mac_open::set_wake(cc.egui_ctx.clone());
        // Files handed over by later launches (single instance). A window
        // without the port takes it over when the one holding it closes.
        let instance_rx = {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = cc.egui_ctx.clone();
            let wake = move || ctx.request_repaint();
            match listener {
                Some(l) => crate::single_instance::serve(l, tx, wake),
                None => crate::single_instance::serve_when_free(tx, wake),
            }
            Some(rx)
        };
        let mut tracker = Tracker::new();
        if let Some(path) = reopened {
            tracker.resume_without_asking(path);
        }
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
        let scanner = Scanner::spawn(cc.egui_ctx.clone(), (!crate::single_instance::is_extra()).then_some(tracker.settings.trash_days));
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
            focused: false,
            shown_title: String::new(),
            window: NativeWindow::default(),
            settings_overlay: SettingsOverlay::default(),
            tracker,
            recent: Vec::new(),
            recent_dirty: true,
            recent_rx: None,
            playlist,
            side: Sidebar::default(),
            was_eof: false,
            was_paused: false,
            deferred_eof: None,
            sleep: Default::default(),
            speed_menu: false,
            library: LibraryView::new(),
            scanner,
            bin: recycle::Bin::default(),
            fill_tx,
            fill_rx,
            opening: Opening::default(),
            quick: QuickPanel::default(),
            sub_margin: 22,
            instance_rx,
            opening_until: 0.0,
            show_library: false,
            lock: LibraryLock { password: library_lock, unlocked: false, dialog: None },
            vr: Panoramic::default(),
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
            hover_thumbs,
            keep_awake: KeepAwake::new(),
            media_keys,
            multi: MultiView::default(),
            multi_drop: Vec::new(),
            now: NowPlaying::default(),
            next_start: None,
            audio: AudioOutputs::new(cc.egui_ctx.clone(), device_volumes),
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

    fn press_ab(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        self.now.ab.press(player.state.position);
        player.set_ab_loop(self.now.ab);
        // B is set at or behind the playhead, so mpv would never reach it.
        if let (Some(a), Some(_)) = (self.now.ab.a, self.now.ab.b) {
            player.seek_to(a, true);
        }
        let text = match (self.now.ab.a, self.now.ab.b) {
            (Some(a), None) => format!("A  {}", fmt_time(a)),
            (Some(a), Some(b)) => tf("A-B loop  {} – {}", &[&fmt_time(a), &fmt_time(b)]),
            _ => tr("A-B loop cleared").to_string(),
        };
        self.show_osd(ctx, text);
    }

    fn jump_chapter(&mut self, ctx: &egui::Context, forward: bool) {
        let Some(player) = &self.player else { return };
        if self.now.marks.chapters.is_empty() {
            self.show_osd(ctx, tr("No chapters in this file"));
            return;
        }
        let pos = player.state.position;
        let target = if forward { self.now.marks.next_chapter(pos) } else { self.now.marks.prev_chapter(pos) };
        let Some(i) = target else {
            self.show_osd(ctx, if forward { tr("Last chapter") } else { tr("First chapter") });
            return;
        };
        let chapter = &self.now.marks.chapters[i];
        player.seek_to(chapter.time, true);
        let text = format!("{} / {}  {}", i + 1, self.now.marks.chapters.len(), chapter.title);
        self.show_osd(ctx, text);
    }

    /// To the next or previous part watched again and again.
    fn jump_replayed(&mut self, ctx: &egui::Context, forward: bool) {
        let Some(player) = &self.player else { return };
        let Some(parts) = self.tracker.replayed().filter(|p| !p.is_empty()) else {
            let why = if self.tracker.incognito {
                tr("Rewatched parts are hidden in private mode")
            } else if !self.tracker.settings.show_replays {
                tr("Rewatched parts are off. Turn them on in Settings → History")
            } else {
                tr("No rewatched parts yet. They show after watching a part 3 times")
            };
            self.show_osd(ctx, why);
            return;
        };
        let (pos, duration) = (player.state.position, player.state.duration);
        let target = if forward { parts.next(pos, duration) } else { parts.prev(pos, duration) };
        let Some(i) = target else {
            self.show_osd(ctx, if forward { tr("No rewatched part after this") } else { tr("No rewatched part before this") });
            return;
        };
        let at = parts.list[i].landing(duration);
        player.seek_to(at, true);
        let text = format!("{}  {} / {}   {}", tr("Rewatched"), i + 1, parts.list.len(), fmt_time(at));
        self.show_osd(ctx, text);
    }

    fn add_bookmark(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        let (pos, path) = (player.state.position, player.state.path.clone());
        let Some(key) = self.now.marks.key.clone() else {
            self.show_osd(ctx, tr("Bookmarks need a local file"));
            return;
        };
        if self.tracker.incognito {
            self.show_osd(ctx, tr("Bookmarks aren't saved in private mode"));
            return;
        }
        if self.now.marks.has_bookmark_near(pos) {
            self.show_osd(ctx, tr("Already bookmarked here"));
            return;
        }
        let Some(store) = &self.tracker.store else {
            self.show_osd(ctx, tr(NOT_SAVED));
            return;
        };
        let label = self.now.marks.chapter_at(pos).map_or("", |i| self.now.marks.chapters[i].title.as_str());
        if !store.add_bookmark(&key, &path, pos, label) {
            self.show_osd(ctx, tr(NOT_SAVED));
            return;
        }
        self.now.marks.bookmarks = store.bookmarks(&key);
        self.show_osd(ctx, tf("Bookmarked  {}", &[&fmt_time(pos)]));
    }

    /// Ctrl+D / the player's star: favorite the current file.
    fn toggle_favorite(&mut self, ctx: &egui::Context) {
        let Some((path, pos)) = self.player.as_ref().map(|p| (p.state.path.clone(), p.state.position)) else { return };
        // The moment it's at, unless that's the very start.
        let at = (pos.is_finite() && pos >= 1.0).then_some(pos);
        match self.library.toggle_favorite_path(&path, at) {
            Some(on) => {
                self.now.fav = Some(on);
                let msg = match (on, at) {
                    (true, Some(at)) => tf("★ Added to favorites at {}", &[&fmt_time(at)]),
                    (true, None) => tr("★ Added to favorites").to_owned(),
                    (false, _) => tr("Removed from favorites").to_owned(),
                };
                self.show_osd(ctx, msg);
            }
            None => self.show_osd(ctx, tr("Only library videos can be favorited")),
        }
    }

    fn play_index(&mut self, i: usize) {
        self.deferred_eof = None;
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
        let has_override = self.playlist.next_up().is_some();
        match self.playlist.next(true) {
            Some(i) if Some(i) == cur && !has_override => {
                // Repeat one: rewind instead of reloading.
                if let Some(p) = &self.player {
                    p.play();
                }
            }
            Some(i) => self.play_index(i),
            None if self.playlist.len() == 1 && !self.was_paused => {
                // mpv pauses itself at EOF. Only resume an actual end, never a paused seek.
                self.deferred_eof = Some(self.playlist.generation());
            }
            None => {}
        }
    }

    /// Keeps loop/shuffle on the queue in sync with saved settings.
    fn sync_playlist_settings(&mut self) {
        let s = &self.tracker.settings;
        self.playlist.set_loop_mode(s.loop_mode);
        if self.playlist.shuffle() != s.shuffle {
            self.playlist.set_shuffle(s.shuffle);
        }
    }
}

impl App {
    fn on_signal(&mut self, ctx: &egui::Context, signal: Signal, now: f64) {
        match signal {
            Signal::Loaded => {
                self.opening.loaded();
                self.on_file_loaded(now);
            }
            Signal::Closed | Signal::Failed(_) => {
                self.tracker.finish();
                self.recent_dirty = true;
                // Progress and play counts shown on cards may have changed.
                self.library.mark_dirty();
                if let Signal::Failed(why) = signal {
                    self.on_open_failed(ctx, &why);
                }
            }
            Signal::Screenshot(true) => self.show_osd(ctx, "SCREENSHOT  → DESKTOP"),
            Signal::Screenshot(false) => self.show_osd(ctx, tr("Couldn't save the screenshot")),
            Signal::Subtitles(true) => self.show_osd(ctx, "SUBTITLE  LOADED"),
            Signal::Subtitles(false) => self.show_osd(ctx, tr("Couldn't load the subtitles")),
        }
    }

    /// Keeps everything that depends on what's playing up to date.
    fn follow_player(&mut self, ctx: &egui::Context, now: f64) {
        let Some(player) = &mut self.player else { return };
        // Its reads wait for the core, which waits on rendering while a file opens.
        if now - self.last_refresh_check > REFRESH_CHECK_SECS && self.now.opening_at_frame.is_none() {
            self.last_refresh_check = now;
            player.sync_refresh();
        }
        self.tracker.tick(&player.state);
        if self.tracker.waits_for_database() || self.multi.waits_for_database() {
            ctx.request_repaint_after_secs(1.0);
        }
        let st = &player.state;
        if !st.idle {
            self.side.metadata.set_playing_duration(&st.path, st.duration);
        }
        let (awake_playing, awake_video) = if self.multi.on {
            self.multi.playback_state(player)
        } else {
            (!st.idle && !st.paused && !st.eof, st.width > 0)
        };
        self.keep_awake.set(hold_for(awake_playing, awake_video));
        if let Some(keys) = &mut self.media_keys {
            // The video the keys act on.
            let st = if self.multi.on { &self.multi.focused(player).state } else { st };
            keys.publish(st, self.tracker.incognito);
        }
        let eof = player.state.eof && !player.state.idle;
        let eof_edge = eof && !self.was_eof;
        self.was_eof = eof;
        if !eof {
            self.deferred_eof = None;
            self.was_paused = !player.state.idle && player.state.paused;
        }
        let idle = player.state.idle;
        if idle && !self.multi.on {
            // Stopped: nothing of the last file stays around, its marks included.
            self.now = NowPlaying::default();
        }
        self.tick_sleep_timer(ctx, eof_edge);
        if idle && self.recent_dirty {
            self.recent_dirty = false;
            self.find_recent(ctx);
        }
        if let Some(rx) = &self.recent_rx {
            match rx.try_recv() {
                Ok(recent) => {
                    self.recent = recent;
                    self.recent_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.recent_rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    /// Looks for the latest videos that are still there, on a thread: a disk
    /// that's asleep or a server that's gone takes its time to say so.
    fn find_recent(&mut self, ctx: &egui::Context) {
        let entries = self.tracker.recent(RECENT_LOOKED_AT);
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new().name("recent-files".into()).spawn(move || {
            let _ = tx.send(crate::history::still_there(entries, RECENT_SHOWN));
            wake.request_repaint();
        });
        match spawned {
            Ok(_) => self.recent_rx = Some(rx),
            Err(err) => eprintln!("Cannot look for recent files: {err}"),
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
        if self.now.resume_prompt.is_some_and(|(_, at)| now - at > RESUME_PROMPT_SECS) {
            self.now.resume_prompt = None;
        }
        let was_pip = self.window.pip.on;
        self.handle_input(&ctx);
        self.sync_window_frame(&ctx);
        self.library.hide_history = self.tracker.incognito;
        self.settle_opening();
        self.sync_vr(&ctx);
        self.sync_device_volume(&ctx);
        self.flush_open(&ctx);

        let full = ctx.content_rect();
        self.bring_on_screen(&ctx);
        self.remember_window_place(&ctx, was_pip);
        let painter = ui.painter().clone();
        let playing = self.player.as_ref().is_some_and(|p| !p.state.idle);
        painter.rect_filled(full, 0.0, if playing { Color32::BLACK } else { theme::bg() });
        let lay = self.frame_layout(ui, full);
        let FrameLayout { stage, now, pointer, frameless, .. } = lay;

        if let Some(err) = &self.error {
            background::set_playing(false);
            draw_error(&painter, full, err);
            // A new version may well be what fixes it.
            if self.update_dialog_visible() {
                self.draw_update_dialog(ui, full);
            }
            self.draw_osd_layer(&ctx, &painter, stage);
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
        if self.window.pip.on && !s.idle {
            let aspect = if s.width > 0 && s.height > 0 { s.width as f32 / s.height as f32 } else { 0.0 };
            self.pip_resize_grips(ui, full, aspect);
        }
        if self.window.pip.on && (s.idle || surface.double_clicked()) {
            self.toggle_pip(&ctx);
        } else if surface.double_clicked() && !s.idle && !multi {
            let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fs));
        }
        self.handle_video_click(&ctx, &surface, stage, s.idle);

        let mut window_controls_alpha = 0.0;

        if s.idle {
            self.quick.close();
        }
        if multi {
            self.multi_titlebar(ui, stage, now, pointer);
        } else if s.idle {
            self.show_idle_page(ui, stage);
        } else {
            window_controls_alpha = self.draw_playback(ui, &painter, &lay, &s, surface.hovered());
        }

        self.draw_osd_layer(&ctx, &painter, stage);

        self.draw_frame_sidebar(ui, &lay);
        // On the video, left of the playlist: over the playlist they'd sit on
        // its loop and shuffle buttons.
        if window_controls_alpha > 0.0 {
            draw_frameless_window_controls(ui, stage, window_controls_alpha, TEXT);
        }

        self.draw_drop_overlay(&ctx, &painter, full);

        self.draw_bin_undo(&ctx, full);
        self.draw_overlays(ui, full);
    }

    /// Runs on every wakeup, even while the window is minimized, so progress
    /// and play counts stay accurate during background playback.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.library.poll_background(ctx);
        self.poll_bin(ctx);
        if self.settings_overlay.panel.poll_bin(ctx) {
            self.library.mark_dirty();
            self.recent_dirty = true;
        }
        if self.side.metadata.poll(ctx, &mut self.playlist) {
            self.side.scroll_to_current = true;
        }
        if let Some(path) = self.multi.pump(self.player.as_ref()) {
            self.show_osd(ctx, tf("Couldn't open: {}", &[&crate::library_ui::base_name(&path)]));
        }
        let now = ctx.input(|i| i.time);
        if std::mem::take(&mut self.tracker.store_failed) {
            self.osd = Some((tr("Couldn't open the history. Progress and settings won't be saved.").into(), now, STORE_FAILED_SECS));
        }
        for signal in self.player.as_mut().map(Player::pump).unwrap_or_default() {
            self.on_signal(ctx, signal, now);
        }
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.reload_multi_window();
        }
        self.focused = focused;
        self.take_incoming(ctx);
        self.receive_listed(ctx);
        if self.library.take_rescan() {
            self.scanner.scan();
        }
        while let Ok(msg) = self.scanner.rx.try_recv() {
            match msg {
                ScanMsg::Changed => self.library.mark_dirty(),
                ScanMsg::Scanning(found) => self.library.scanned(found),
                ScanMsg::Probing(done, total) => self.library.probed(done, total),
                ScanMsg::Maintenance { recovery_pending, cleanup_failed } => self.library.maintenance_status(recovery_pending, cleanup_failed),
                ScanMsg::Failed => self.library.scan_failed(),
                ScanMsg::Idle => self.library.scan_finished(),
            }
        }
        self.hover_thumbs.receive(ctx);
        self.follow_player(ctx, now);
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
        self.tracker.flush_settings();
        // Only the first window's place is kept; the others open beside it.
        if let (Some(place), Some(store)) = (self.window.place, &self.tracker.store)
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
        self.scanner.quit();
        self.library.shut_down();
        // Finish every pane before the main tracker clears history on exit.
        self.multi.shut_down(gl);
        self.tracker.shutdown();
        // Release mpv file handles and drain recycle workers under the same
        // shutdown deadline. Interrupted renames are journaled for restart.
        if let Some(player) = &self.player { player.stop_and_wait(); }
        self.settings_overlay.panel.finish_bin();
        self.bin.finish();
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
