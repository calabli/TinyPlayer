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

/// A step that needs the library's password, or a confirmation.
enum LockDialog {
    Unlock { password: String, error: bool },
    Set { first: String, second: String, error: Option<&'static str> },
    Disable { password: String, error: bool },
    Clear { password: String, error: bool },
    /// Clears the library and the password, for a forgotten one.
    Forgot,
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
    sidebar_open: bool,
    sidebar_reveal_until: f64,
    /// Index of the playlist row being dragged.
    drag_from: Option<usize>,
    was_eof: bool,
    sleep: crate::sleep_timer::SleepTimer,
    side_rect: Rect,
    side_scroll: f32,
    /// The sidebar shows chapters and bookmarks instead of the playlist.
    side_marks: bool,
    scroll_to_current: bool,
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
    /// The stored password; None if the library has none.
    library_lock: Option<String>,
    library_unlocked: bool,
    lock_dialog: Option<LockDialog>,
    /// The playing file's panoramic format; None for an ordinary video.
    vr: Option<vr::Format>,
    vr_look: vr::Look,
    /// A new file's format is decided once its frame size is known.
    vr_pending: bool,
    /// The panorama pass failed; turned off before the next frame.
    vr_error: Option<String>,
    /// The title bar is currently hidden.
    frameless: bool,
    /// When the video was clicked, while waiting to see if a second click follows.
    pending_click: Option<f64>,
    updater: Updater,
    /// Show the update dialog at the next quiet moment.
    update_dialog: bool,
    /// The check that runs by itself at startup has been considered.
    update_check_done: bool,
    /// The viewer asked for this check, so a skipped version still shows.
    update_check_manual: bool,
    crop_detect: CropDetect,
    last_refresh_check: f64,
    always_on_top: bool,
    pip: bool,
    output_monitor: OutputMonitor,
    device_volumes: DeviceVolumes,
    output_device: Option<OutputDevice>,
    /// Where the window goes back to when leaving picture-in-picture.
    pip_restore: Option<crate::WindowPlace>,
    /// Longest side of the floating window, kept when it's reopened.
    pip_side: f32,
    pip_resize: Option<float_window::Resize>,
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
            sidebar_open: false,
            sidebar_reveal_until: 0.0,
            drag_from: None,
            was_eof: false,
            sleep: Default::default(),
            side_rect: Rect::NOTHING,
            side_scroll: 0.0,
            side_marks: false,
            scroll_to_current: false,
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
            library_lock,
            library_unlocked: false,
            lock_dialog: None,
            vr: None,
            vr_look: vr::Look::default(),
            vr_pending: false,
            vr_error: None,
            frameless: false,
            pending_click: None,
            updater: Updater::new(),
            update_dialog: false,
            // The first window checks; a further one doesn't ask GitHub again.
            update_check_done: crate::single_instance::is_extra(),
            update_check_manual: false,
            crop_detect: CropDetect::new(),
            last_refresh_check: 0.0,
            always_on_top: false,
            pip: false,
            output_monitor: OutputMonitor::start(cc.egui_ctx.clone()),
            device_volumes,
            output_device: None,
            pip_restore: None,
            pip_side: PIP_MAX_SIDE,
            pip_resize: None,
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

    fn auto_update_check(&mut self, ctx: &egui::Context, now: f64) {
        if self.update_check_done {
            return;
        }
        if now < UPDATE_CHECK_DELAY_SECS {
            // An idle window draws no frames, so ask for the one that does this.
            ctx.request_repaint_after_secs((UPDATE_CHECK_DELAY_SECS - now) as f32);
            return;
        }
        self.update_check_done = true;
        let settings = &self.tracker.settings;
        if !settings.auto_update || self.tracker.incognito {
            return;
        }
        let last = self.tracker.store.as_ref().and_then(|s| s.get_value("update_checked_at"));
        let last: i64 = last.and_then(|v| v.parse().ok()).unwrap_or(0);
        if crate::history::now_secs() - last >= update::CHECK_EVERY_SECS {
            self.updater.check(ctx);
        }
    }

    fn on_update_event(&mut self, ctx: &egui::Context, event: PollResult) {
        match event {
            PollResult::CheckFinished(found) => {
                let manual = std::mem::take(&mut self.update_check_manual);
                let Some(store) = &self.tracker.store else { return };
                store.set_value("update_checked_at", &crate::history::now_secs().to_string());
                let Some(version) = found else { return };
                let skipped = store.get_value("update_skipped").as_deref() == Some(version.as_str());
                if manual {
                    self.update_dialog = true;
                } else if skipped {
                    self.updater.dismiss();
                } else if self.tracker.settings.auto_download && update::can_update() {
                    self.updater.start_download(ctx);
                } else {
                    self.update_dialog = true;
                }
            }
            PollResult::Ready => {
                // Applies even if the viewer never answers the dialog.
                self.updater.install_on_exit = true;
                self.update_dialog = true;
            }
            // A background download stays quiet: the next check tries again.
            PollResult::Failed => {}
        }
    }

    fn restart_to_update(&mut self, ctx: &egui::Context) {
        let Some(prepared) = self.updater.take_prepared() else { return };
        if update::install(&prepared, true) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.show_osd(ctx, tr("Couldn't install the update"));
        }
    }

    /// The usual update steps, in a dialog over everything else.
    fn draw_update_dialog(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let Some(dialog) = self.updater.dialog() else {
            self.update_dialog = false;
            return;
        };
        let (title, body, buttons): (String, String, Vec<(&str, UpdateAction)>) = match dialog {
            Dialog::Available { version, notes, can_update } => {
                let title = tf("Version {} is available", &[&version]);
                let current = tf("Version {}", &[&update::CURRENT_VERSION]);
                let body = if notes.is_empty() { current } else { format!("{current}\n\n{notes}") };
                if can_update {
                    let buttons = vec![
                        (tr("Update now"), UpdateAction::Download),
                        (tr("Remind me later"), UpdateAction::Later),
                        (tr("Skip this version"), UpdateAction::Skip(version.to_string())),
                    ];
                    (title, body, buttons)
                } else {
                    let body = format!("{body}\n\n{}", tr("This copy can't update itself. Please download the new package"));
                    (title, body, vec![(tr("OK"), UpdateAction::Later)])
                }
            }
            Dialog::Downloading { version, done, total } => {
                let mb = |v: u64| v as f64 / 1_048_576.0;
                let body = if total > 0 { format!("{:.1} / {:.1} MB", mb(done), mb(total)) } else { format!("{:.1} MB", mb(done)) };
                (tf("Downloading {}", &[&version]), body, vec![(tr("Cancel"), UpdateAction::Cancel)])
            }
            Dialog::Ready { version } => {
                let buttons = vec![(tr("Restart now"), UpdateAction::Restart), (tr("Later"), UpdateAction::Close)];
                (tf("Version {} is ready", &[&version]), tr("Restart to finish updating. If you choose later, it installs when you quit.").to_string(), buttons)
            }
            Dialog::Failed { reason } => {
                let buttons = vec![(tr("Retry"), UpdateAction::Download), (tr("OK"), UpdateAction::Later)];
                (tr("Update failed").to_string(), tr(reason).to_string(), buttons)
            }
        };
        let progress = match self.updater.dialog() {
            Some(Dialog::Downloading { done, total, .. }) if total > 0 => Some((done as f32 / total as f32).clamp(0.0, 1.0)),
            Some(Dialog::Downloading { .. }) => Some(0.0),
            _ => None,
        };

        let p = ui.painter().clone();
        let w = 420.0_f32.min(full.width() - 32.0);
        let wrap = w - 48.0;
        let title_g = p.layout(title, FontId::proportional(16.0), theme::text(), wrap);
        let body_g = p.layout(body, FontId::proportional(13.0), theme::text_2(), wrap);
        let extra = if progress.is_some() { 22.0 } else { 0.0 };
        let h = 24.0 + title_g.size().y + 12.0 + body_g.size().y + extra + 20.0 + 32.0 + 20.0;
        let panel = Rect::from_center_size(full.center(), vec2(w, h.min(full.height() - 32.0)));
        p.rect_filled(full, 0.0, theme::scrim(150));
        let _blocker = ui.interact(full, ui.scope_id().with("update_blocker"), Sense::click_and_drag());
        p.rect_filled(panel, 10.0, theme::panel());
        p.rect_stroke(panel, 10.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
        let mut y = panel.top() + 24.0;
        let left = panel.left() + 24.0;
        let title_h = title_g.size().y;
        p.galley(pos2(left, y), title_g, theme::text());
        y += title_h + 12.0;
        let body_h = body_g.size().y;
        p.galley(pos2(left, y), body_g, theme::text_2());
        y += body_h;
        if let Some(f) = progress {
            y += 12.0;
            let track = Rect::from_min_size(pos2(left, y), vec2(wrap, 6.0));
            p.rect_filled(track, 3.0, theme::tint(30));
            p.rect_filled(Rect::from_min_size(track.min, vec2(wrap * f, 6.0)), 3.0, ACCENT);
            ctx.request_repaint_after_secs(0.2);
        }

        let mut action = None;
        let mut right = panel.right() - 24.0;
        let cy = panel.bottom() - 36.0;
        for (i, (label, act)) in buttons.into_iter().enumerate() {
            let primary = i == 0;
            let color = if primary { Color32::WHITE } else { theme::text() };
            let g = p.layout_no_wrap(label.to_string(), FontId::proportional(13.0), color);
            let bw = (g.size().x + 28.0).max(72.0);
            let r = Rect::from_center_size(pos2(right - bw / 2.0, cy), vec2(bw, 32.0));
            let resp = ui.interact(r, ui.scope_id().with(("update_btn", i)), Sense::click());
            if primary {
                p.rect_filled(r, 6.0, if resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.15) } else { ACCENT });
            } else {
                p.rect_stroke(r, 6.0, Stroke::new(1.0, if resp.hovered() { ACCENT } else { theme::line() }), StrokeKind::Inside);
            }
            p.galley(r.center() - g.size() / 2.0, g, color);
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                action = Some(act);
            }
            right = r.left() - 10.0;
        }

        match action {
            Some(UpdateAction::Download) => self.updater.start_download(&ctx),
            Some(UpdateAction::Later) => {
                self.updater.dismiss();
                self.update_dialog = false;
            }
            Some(UpdateAction::Skip(version)) => {
                if let Some(store) = &self.tracker.store {
                    store.set_value("update_skipped", &version);
                }
                self.updater.dismiss();
                self.update_dialog = false;
            }
            Some(UpdateAction::Cancel) => {
                self.updater.cancel_download();
                self.update_dialog = false;
            }
            Some(UpdateAction::Restart) => self.restart_to_update(&ctx),
            Some(UpdateAction::Close) => self.update_dialog = false,
            None => {}
        }
    }

    /// The title bar goes away in picture-in-picture and, when that's on,
    /// during playback. It comes back for the library, which needs it, and
    /// for full screen, which manages the window by itself.
    fn sync_window_frame(&mut self, ctx: &egui::Context) {
        let playing = self.player.as_ref().is_some_and(|p| {
            !p.state.idle || (self.multi.on && self.multi.video_count(p) > 0)
        });
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let wanted = self.pip || (self.tracker.settings.frameless && playing && !fullscreen);
        if wanted != self.frameless {
            self.frameless = wanted;
            ctx.send_viewport_cmd(ViewportCommand::Decorations(!wanted));
        }
    }

    fn set_frameless(&mut self, ctx: &egui::Context, on: bool) {
        self.tracker.settings.frameless = on;
        self.tracker.save_settings();
        self.show_osd(ctx, if on { tr("Frameless: on") } else { tr("Frameless: off") });
    }

    fn apply_window_level(&self, ctx: &egui::Context) {
        let on_top = self.always_on_top || self.pip;
        let level = if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
    }

    fn toggle_on_top(&mut self, ctx: &egui::Context) {
        self.always_on_top = !self.always_on_top;
        self.apply_window_level(ctx);
        self.show_osd(ctx, if self.always_on_top { tr("Always on top: on") } else { tr("Always on top: off") });
    }

    /// Shrinks the window to a borderless, always-on-top video in the corner
    /// of the screen, or puts it back where it was.
    fn toggle_pip(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            self.show_osd(ctx, tr("Exit full screen first"));
            return;
        }
        self.pip = !self.pip;
        self.pip_resize = None;
        self.apply_window_level(ctx);
        float_window::follow_spaces(self.pip);
        if self.pip {
            self.pip_restore = self.window_place;
            self.sidebar_open = false;
            self.side_rect = Rect::NOTHING;
            self.speed_menu = false;
            self.quick.close();
            let (w, h) = self.player.as_ref().map_or((0, 0), |p| (p.state.width, p.state.height));
            let monitor = ctx.input(|i| i.viewport().monitor_size);
            let size = monitor.map_or(pip_size(w, h, self.pip_side), |m| pip_fit(pip_size(w, h, self.pip_side), m));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(PIP_MIN_SIZE.into()));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            if let Some(monitor) = monitor {
                let corner = (monitor - size - vec2(PIP_MARGIN, PIP_MARGIN)).to_pos2();
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(corner));
            }
        } else {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(NORMAL_MIN_SIZE.into()));
            if let Some(p) = self.pip_restore.take() {
                self.window_place = Some(p);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(p.w, p.h)));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(p.x, p.y)));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(p.maximized));
            }
        }
    }

    /// Edge and corner grips of the floating window. Called after the video
    /// surface so they take the press, and before the buttons so those win.
    fn pip_resize_grips(&mut self, ui: &mut egui::Ui, full: Rect, aspect: f32) {
        let ctx = ui.ctx().clone();
        let window = ctx.input(|i| i.viewport().inner_rect);
        for grip in float_window::Grip::ALL {
            let rect = grip.rect(full, PIP_GRIP_EDGE, PIP_GRIP_CORNER);
            let id = ui.scope_id().with(("pip_grip", grip.x, grip.y));
            let resp = ui.interact(rect, id, Sense::drag());
            if resp.hovered() {
                ctx.set_cursor_icon(grip.cursor());
            }
            if resp.drag_started() {
                self.pip_resize = window.and_then(|w| float_window::Resize::begin(grip, w));
            }
        }

        let Some(resize) = self.pip_resize else { return };
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.pip_resize = None;
            return;
        }
        ctx.set_cursor_icon(resize.grip().cursor());
        ctx.request_repaint();
        let screen = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(f32::MAX, f32::MAX));
        let target = resize.target(ctx.pixels_per_point(), aspect, PIP_MIN_SIZE.into(), screen);
        if let (Some(target), Some(window)) = (target, window)
            && target != window {
                self.pip_side = target.width().max(target.height());
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(target.size()));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(target.min));
            }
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

    /// A click on the picture plays or pauses, once it's clear that it isn't
    /// the start of a double-click.
    fn handle_video_click(&mut self, ctx: &egui::Context, surface: &egui::Response, stage: Rect, idle: bool) {
        let now = ctx.input(|i| i.time);
        if surface.double_clicked() || idle {
            self.pending_click = None;
        } else if surface.clicked() {
            let pos = ctx.input(|i| i.pointer.interact_pos());
            // These all have their own use for a click: the bars' empty parts,
            // the sidebar, and a click that just closes an open menu or panel.
            let on_bar = pos.is_some_and(|p| p.y > stage.bottom() - BAR_H - 8.0 && p.x < stage.right());
            let on_side = pos.is_some_and(|p| self.side_rect.contains(p));
            let menu_open = self.speed_menu || self.quick.open;
            if !self.pip && !on_bar && !on_side && !menu_open {
                self.pending_click = Some(now);
            }
        }
        let Some(at) = self.pending_click else { return };
        let left = CLICK_DELAY_SECS - (now - at);
        if left > 0.0 {
            ctx.request_repaint_after_secs(left as f32);
            return;
        }
        self.pending_click = None;
        if let Some(player) = &self.player {
            let resuming = player.state.paused || player.state.eof;
            player.toggle_pause();
            self.show_osd(ctx, if resuming { "PLAY" } else { "PAUSE" });
        }
    }

    fn apply_view(&mut self, ctx: &egui::Context, osd: bool) {
        if let Some(p) = &self.player {
            p.set_view(self.view);
        }
        if osd {
            self.show_osd(ctx, tf("Zoom  {}%", &[&self.view.percent()]));
        }
    }

    /// `delta` is in log2 steps. A panorama changes its field of view instead.
    fn zoom_view(&mut self, ctx: &egui::Context, delta: f64, osd: bool) {
        if self.vr.is_some() {
            self.vr_look.zoom_by(delta);
            if osd {
                self.show_osd(ctx, tf("Field of view  {}°", &[&self.vr_look.fov_degrees()]));
            }
        } else {
            self.view.zoom_by(delta);
            self.apply_view(ctx, osd);
        }
    }

    fn reset_view(&mut self, ctx: &egui::Context, osd: bool) {
        if self.vr.is_some() {
            self.vr_look = vr::Look::default();
            if osd {
                self.show_osd(ctx, tf("Field of view  {}°", &[&self.vr_look.fov_degrees()]));
            }
        } else {
            self.view = View::default();
            self.apply_view(ctx, osd);
        }
    }

    /// `remember` keeps the choice for this file. Zoom and crop don't apply
    /// to a panorama, so they're dropped.
    fn set_vr(&mut self, ctx: &egui::Context, format: Option<vr::Format>, remember: bool) {
        if self.vr.is_none() {
            self.vr_look = vr::Look::default();
        }
        self.vr = format;
        self.view = View::default();
        self.quick.crop = Crop::Off;
        let Some(p) = &self.player else { return };
        p.set_view(self.view);
        p.set_crop(None);
        p.set_panorama(format.is_some(), &self.tracker.settings);
        if remember && !self.tracker.incognito
            && let (Some(store), Some(key)) = (&self.tracker.store, crate::history::file_key(&p.state.path)) {
                store.set_value(&format!("vr:{key}"), vr::Format::stored(format));
            }
        let text = format.map_or_else(|| tr("VR panorama off").to_string(), |f| format!("VR  {}", f.label()));
        self.show_osd(ctx, text);
    }

    fn toggle_vr(&mut self, ctx: &egui::Context) {
        let Some(p) = &self.player else { return };
        let (w, h) = (p.state.width, p.state.height);
        let format = match self.vr {
            Some(_) => None,
            None => Some(vr::from_name(&p.state.path, w, h).unwrap_or_else(|| vr::guess(w, h))),
        };
        self.set_vr(ctx, format, true);
    }

    /// The choice saved for a file wins over what its name suggests.
    fn sync_vr(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.vr_error.take() {
            eprintln!("VR: {e}");
            self.set_vr(ctx, None, false);
            self.show_osd(ctx, tr("This computer's graphics can't show VR panoramas"));
        }
        if !self.vr_pending {
            return;
        }
        let Some(p) = &self.player else { return };
        let size = |name| p.mpv.get_string(name).and_then(|v| v.parse::<i64>().ok());
        let (Some(w), Some(h)) = (size("video-params/w"), size("video-params/h")) else { return };
        self.vr_pending = false;
        let saved = match (&self.tracker.store, crate::history::file_key(&p.state.path)) {
            (Some(store), Some(key)) => store.get_value(&format!("vr:{key}")),
            _ => None,
        };
        let format = match saved {
            Some(text) => vr::Format::from_stored(&text),
            None => vr::from_name(&p.state.path, w, h),
        };
        if format.is_some() {
            self.set_vr(ctx, format, false);
        }
    }

    fn apply_crop(&mut self, ctx: &egui::Context) {
        let Some(p) = &self.player else { return };
        match self.quick.crop {
            Crop::Off => p.set_crop(None),
            Crop::Ratio(r) => {
                let area = view::crop_to_ratio(p.state.width, p.state.height, r);
                p.set_crop(area.as_deref());
                if area.is_none() {
                    self.show_osd(ctx, tr("Already this shape"));
                }
            }
            Crop::Auto if p.state.path.contains("://") => self.show_osd(ctx, tr("Local files only")),
            Crop::Auto => {
                self.crop_detect.start(ctx, p.state.path.clone());
                self.show_osd(ctx, tr("Detecting black bars…"));
            }
        }
    }

    fn on_crop_detected(&mut self, ctx: &egui::Context, path: &str, area: Option<crate::crop_detect::Area>) {
        let Some(p) = &self.player else { return };
        // The viewer may have moved on while the detector ran.
        if path != p.state.path || self.quick.crop != Crop::Auto {
            return;
        }
        let frame = (p.state.width, p.state.height);
        match area.and_then(|a| view::crop_from_detected(frame, a)) {
            Some(crop) => {
                p.set_crop(Some(&crop));
                self.show_osd(ctx, tr("Black bars removed"));
            }
            None => {
                self.quick.crop = Crop::Off;
                self.show_osd(ctx, tr("No black bars found"));
            }
        }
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

    /// Opens the sidebar on the playlist or the marks, or closes it if it's
    /// already showing that.
    fn show_side(&mut self, ctx: &egui::Context, marks: bool) {
        if !self.sidebar_open || self.side_marks == marks {
            self.toggle_sidebar(ctx);
        } else {
            self.sidebar_reveal_until = ctx.input(|i| i.time) + HIDE_AFTER;
        }
        self.side_marks = marks;
    }

    fn handle_media_key(&mut self, ctx: &egui::Context, cmd: MediaCmd) {
        match cmd {
            MediaCmd::Next => self.play_next(ctx),
            MediaCmd::Prev => self.play_prev(ctx),
            MediaCmd::Toggle | MediaCmd::Play | MediaCmd::Pause | MediaCmd::Stop => {
                let Some(player) = &self.player else { return };
                match cmd {
                    MediaCmd::Toggle => player.toggle_pause(),
                    MediaCmd::Play => player.mpv.set_flag("pause", false),
                    MediaCmd::Pause => player.mpv.set_flag("pause", true),
                    _ => player.stop(),
                }
            }
        }
    }

    fn open_dialog(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter(tr("Media files"), playlist::MEDIA_EXTS)
            .add_filter(tr("All files"), &["*"])
            .pick_files()
        {
            self.pending_open
                .extend(files.into_iter().map(|p| p.to_string_lossy().into_owned()));
        }
    }

    fn add_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().set_title(tr("Add to library")).pick_folder()
            && self.library.add_folder(&dir.to_string_lossy()) {
                self.scanner.scan();
                self.show_library = true;
            }
    }

    fn library_locked(&self) -> bool {
        self.library_lock.is_some() && !self.library_unlocked
    }

    /// Goes to the library, asking for its password first if it has one.
    fn open_library(&mut self) {
        if self.library_locked() {
            self.lock_dialog = Some(LockDialog::Unlock { password: String::new(), error: false });
        } else {
            self.show_library = true;
        }
    }

    fn save_lock(&mut self, sealed: Option<String>) {
        if let Some(store) = &self.tracker.store {
            store.set_value(library_lock::SETTING, sealed.as_deref().unwrap_or(""));
        }
        self.library_lock = sealed;
    }

    fn clear_library(&mut self, ctx: &egui::Context) {
        self.library.clear();
        self.scanner.scan();
        self.show_library = false;
        self.show_osd(ctx, tr("Library cleared"));
    }

    fn lock_dialogs(&mut self, ctx: &egui::Context, id: egui::Id) {
        let Some(mut dialog) = self.lock_dialog.take() else { return };
        let sealed = self.library_lock.clone().unwrap_or_default();
        let right = |password: &str| library_lock::verify(&sealed, password);
        let mut close = false;
        let mut enter = false;
        let mut then: Option<Then> = None;
        let password_field = |ui: &mut egui::Ui, text: &mut String, hint: &str, focus: bool, enter: &mut bool| {
            let edit = ui.add(egui::TextEdit::singleline(text).password(true).hint_text(hint).desired_width(f32::INFINITY));
            if focus && !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            *enter |= edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        };
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(340.0);
            let wrong = tr("Wrong password");
            match &mut dialog {
                LockDialog::Unlock { password, error } => {
                    ui.label(tr("Enter the library password"));
                    ui.add_space(6.0);
                    password_field(ui, password, tr("Password"), true, &mut enter);
                    if *error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), wrong);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Open library")).clicked() || enter {
                            if right(password) {
                                close = true;
                                then = Some(Box::new(|app| {
                                    app.library_unlocked = true;
                                    app.show_library = true;
                                }));
                            } else {
                                *error = true;
                                password.clear();
                            }
                        }
                        if ui.button(tr("Forgot password")).clicked() {
                            then = Some(Box::new(|app| app.lock_dialog = Some(LockDialog::Forgot)));
                            close = true;
                        }
                    });
                }
                LockDialog::Set { first, second, error } => {
                    ui.label(tr("Set a library password"));
                    ui.add_space(6.0);
                    password_field(ui, first, tr("Password, at least 4 characters"), false, &mut enter);
                    password_field(ui, second, tr("Enter it again"), false, &mut enter);
                    ui.colored_label(theme::text_2(), tr("This only guards the library page. Files aren't encrypted."));
                    if let Some(e) = error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), tr(e));
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Set password")).clicked() || enter {
                            if first.chars().count() < library_lock::MIN_LENGTH {
                                *error = Some("Use at least 4 characters");
                            } else if first != second {
                                *error = Some("The two entries don't match");
                            } else {
                                let sealed = library_lock::seal(first);
                                close = true;
                                then = Some(Box::new(move |app| {
                                    app.save_lock(Some(sealed));
                                    app.library_unlocked = true;
                                }));
                            }
                        }
                    });
                }
                LockDialog::Disable { password, error } => {
                    ui.label(tr("Turn off the library password"));
                    ui.add_space(6.0);
                    password_field(ui, password, tr("Password"), true, &mut enter);
                    if *error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), wrong);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Turn off")).clicked() || enter {
                            if right(password) {
                                close = true;
                                then = Some(Box::new(|app| app.save_lock(None)));
                            } else {
                                *error = true;
                                password.clear();
                            }
                        }
                    });
                }
                LockDialog::Clear { password, error } => {
                    ui.label(tr("Clear the library?"));
                    ui.add_space(4.0);
                    ui.colored_label(theme::text_2(), tr("Removes all folders, tags, and sets. Video files and play history stay."));
                    let needs_password = !sealed.is_empty() && !self.library_unlocked;
                    if needs_password {
                        ui.add_space(6.0);
                        password_field(ui, password, tr("Password"), true, &mut enter);
                    }
                    if *error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), wrong);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Clear")).clicked() || enter {
                            if !needs_password || right(password) {
                                close = true;
                                let ctx = ctx.clone();
                                then = Some(Box::new(move |app| app.clear_library(&ctx)));
                            } else {
                                *error = true;
                                password.clear();
                            }
                        }
                    });
                }
                LockDialog::Forgot => {
                    ui.label(tr("Forgot the password?"));
                    ui.add_space(4.0);
                    ui.colored_label(theme::text_2(), tr("The library can only be cleared along with the password. Video files stay, and you can add folders again."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Clear library")).clicked() {
                            close = true;
                            let ctx = ctx.clone();
                            then = Some(Box::new(move |app| {
                                app.clear_library(&ctx);
                                app.save_lock(None);
                            }));
                        }
                    });
                }
            }
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if !close {
            self.lock_dialog = Some(dialog);
        }
        if let Some(step) = then {
            step(self);
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        let (dropped, keys, cmd, shift, scroll, moved) = ctx.input(|i| {
            let dropped: Vec<String> = i
                .raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_string_lossy().into_owned())
                .filter(|p| !p.is_empty())
                .collect();
            let mut keys: Vec<Key> = Vec::new();
            let mut scroll = 0.0f32;
            for e in &i.events {
                match e {
                    egui::Event::Key { key, pressed: true, .. } => keys.push(*key),
                    egui::Event::MouseWheel { delta, .. } => scroll += delta.y,
                    _ => {}
                }
            }
            (dropped, keys, i.modifiers.command, i.modifiers.shift, scroll, i.pointer.delta() != egui::Vec2::ZERO)
        });

        let now = ctx.input(|i| i.time);
        if moved || !keys.is_empty() || scroll != 0.0 {
            self.last_activity = now;
        }
        if self.multi.on && !dropped.is_empty() {
            // Handled in flush_open, where `self` isn't borrowed.
            self.multi_drop.extend(dropped);
        } else {
            self.pending_open.extend(dropped);
        }
        if ctx.egui_wants_keyboard_input() || self.update_dialog || self.lock_dialog.is_some() {
            return;
        }
        if cmd && keys.contains(&Key::N) {
            if self.tracker.settings.multi_window {
                crate::single_instance::open_new_window(&[]);
            } else {
                self.show_osd(ctx, tr("Several windows are off. Turn them on in Settings → Interface"));
            }
            return;
        }
        // The settings overlay is modal: only its own shortcuts apply,
        // in multi-view too.
        if keys.contains(&Key::Comma) && cmd {
            self.settings_open = !self.settings_open;
            return;
        }
        if self.settings_open {
            if keys.contains(&Key::Escape) {
                self.settings_open = false;
            }
            return;
        }
        // In multi-view, keys (full screen too) go to the focused slot.
        if self.multi.on {
            let toggle_frameless = !cmd && keys.contains(&Key::H) && self.multi.video_count(player) > 0;
            if let Some(text) = self.multi.handle_keys(ctx, &keys, player) {
                self.show_osd(ctx, text);
            }
            if toggle_frameless {
                self.set_frameless(ctx, !self.tracker.settings.frameless);
            }
            return;
        }

        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let s = player.state.clone();
        let mut osd: Option<String> = None;
        let mut open_dialog = false;
        let (mut want_next, mut want_prev, mut want_side) = (false, false, false);
        let mut want_fav = false;
        let mut want_reveal = false;
        let (mut want_ab, mut want_on_top, mut want_pip) = (false, false, false);
        let (mut want_bookmark, mut want_marks) = (false, false);
        let mut want_frameless: Option<bool> = None;
        let mut want_zoom: Option<f64> = None;
        let mut want_view_reset = false;
        let mut want_vr = false;
        let mut want_private = false;
        let mut want_chapter: Option<bool> = None;


        for key in keys {
            if let Some((pos, _)) = self.resume_prompt {
                match key {
                    Key::Enter => {
                        player.seek_to(pos, true);
                        self.resume_prompt = None;
                        osd = Some(format!("RESUME  {}", fmt_time(pos)));
                        continue;
                    }
                    Key::Escape => {
                        self.resume_prompt = None;
                        continue;
                    }
                    _ => {}
                }
            }
            match key {
                Key::O if cmd => open_dialog = true,
                Key::P if cmd && shift => want_private = true,
                Key::D if cmd && !s.idle => want_fav = true,
                Key::E if cmd && !s.idle => want_reveal = true,
                Key::Home if !s.idle => {
                    player.seek_to(0.0, true);
                    self.resume_prompt = None;
                    osd = Some("SEEK  00:00".into());
                }
                Key::Space | Key::K if !cmd && !s.idle => {
                    player.toggle_pause();
                    osd = Some(if s.paused || s.eof { "PLAY".into() } else { "PAUSE".into() });
                }
                Key::ArrowLeft | Key::ArrowRight if shift && !s.idle => want_chapter = Some(key == Key::ArrowRight),
                Key::ArrowLeft | Key::ArrowRight if !s.idle => {
                    let step = if cmd { 60.0 } else { 5.0 };
                    let d = if key == Key::ArrowLeft { -step } else { step };
                    player.seek_by(d);
                    let target = (s.position + d).clamp(0.0, s.duration.max(0.0));
                    osd = Some(format!(
                        "{} {}s   {}",
                        if d < 0.0 { "<<" } else { ">>" },
                        step as i32,
                        fmt_time(target)
                    ));
                }
                Key::ArrowUp | Key::ArrowDown if !cmd && !s.idle => {
                    let v = s.volume + if key == Key::ArrowUp { 5.0 } else { -5.0 };
                    player.set_volume(v);
                    osd = Some(format!("VOLUME  {}%", v.clamp(0.0, 150.0).round()));
                }
                Key::M if !cmd && !s.idle => {
                    player.toggle_mute();
                    osd = Some(if s.muted { "UNMUTE".into() } else { "MUTE".into() });
                }
                Key::F | Key::Enter if !cmd && !self.pip && !s.idle => {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
                }
                Key::Escape if fullscreen && !self.quick.open => {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
                Key::Escape if self.pip => want_pip = true,
                Key::Escape if self.frameless && !self.quick.open => want_frameless = Some(false),
                Key::OpenBracket | Key::CloseBracket | Key::OpenCurlyBracket | Key::CloseCurlyBracket if !cmd && !s.idle => {
                    let dir = if matches!(key, Key::OpenBracket | Key::OpenCurlyBracket) { -1 } else { 1 };
                    let sp = if shift { player.nudge_speed(dir) } else { player.step_speed(dir) };
                    osd = Some(format!("SPEED  {}", fmt_speed(sp)));
                }
                Key::Comma | Key::Period if !cmd && !s.idle => {
                    let forward = key == Key::Period;
                    player.frame_step(forward);
                    osd = Some(if forward { tr("Next frame").into() } else { tr("Previous frame").into() });
                }
                Key::Equals | Key::Plus if !cmd && !s.idle => want_zoom = Some(ZOOM_STEP),
                Key::Minus if !cmd && !s.idle => want_zoom = Some(-ZOOM_STEP),
                Key::Num0 if !cmd && !s.idle => want_view_reset = true,
                Key::V if !cmd && !s.idle => want_vr = true,
                Key::B if cmd && !s.idle => want_bookmark = true,
                Key::B if !s.idle => want_ab = true,
                Key::G if !cmd && !s.idle && !self.pip => want_marks = true,
                Key::T if !cmd => want_on_top = true,
                Key::I if !cmd && !s.idle => want_pip = true,
                Key::H if !cmd && !s.idle && !self.pip => {
                    want_frameless = Some(!self.tracker.settings.frameless);
                }
                Key::Backspace if !cmd && !s.idle => {
                    player.set_speed(1.0);
                    osd = Some("SPEED  1.0×".into());
                }
                Key::C if !cmd && !s.idle => {
                    player.cycle_subtitles();
                    osd = Some("SUBTITLE  NEXT".into());
                }
                Key::PageDown | Key::N if !cmd && !s.idle => want_next = true,
                Key::PageUp | Key::P if !cmd && !s.idle => want_prev = true,
                Key::L if !cmd && !self.pip && !s.idle => want_side = true,
                Key::S if cmd && !s.idle => {
                    player.screenshot();
                    osd = Some("SCREENSHOT  → DESKTOP".into());
                }
                _ => {}
            }
        }

        // Over the sidebar the wheel scrolls the list instead of changing volume.
        let over_side = self.sidebar_open
            && ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| self.side_rect.contains(p));
        // With the quick settings or the speed menu open, the wheel belongs to
        // them (their lists scroll), never to the volume.
        let menu_open = self.quick.open || self.speed_menu;
        if over_side {
            self.side_scroll -= scroll;
        } else if menu_open {
        } else if scroll != 0.0 && !s.idle && self.vr.is_some() {
            want_zoom = Some(scroll.signum() as f64 * vr::WHEEL_STEP);
        } else if scroll != 0.0 && !s.idle && cmd {
            want_zoom = Some(scroll.signum() as f64 * ZOOM_STEP);
        } else if scroll != 0.0 && !s.idle {
            let v = s.volume + scroll.signum() as f64 * 5.0;
            player.set_volume(v);
            osd = Some(format!("VOLUME  {}%", v.clamp(0.0, 150.0).round()));
        }

        if let Some(t) = osd {
            self.show_osd(ctx, t);
        }
        if open_dialog {
            self.open_dialog();
        }
        if want_next {
            self.play_next(ctx);
        }
        if want_prev {
            self.play_prev(ctx);
        }
        if want_side {
            self.show_side(ctx, false);
        }
        if want_marks {
            self.show_side(ctx, true);
        }
        if let Some(forward) = want_chapter {
            self.jump_chapter(ctx, forward);
        }
        if want_bookmark {
            self.add_bookmark(ctx);
        }
        if want_fav {
            self.toggle_favorite(ctx);
        }
        if want_reveal {
            self.show_osd(ctx, crate::library_ui::reveal_playing(&s.path));
        }
        if want_ab {
            self.press_ab(ctx);
        }
        if let Some(on) = want_frameless {
            self.set_frameless(ctx, on);
        }
        if let Some(d) = want_zoom {
            self.zoom_view(ctx, d, true);
        }
        if want_view_reset {
            self.reset_view(ctx, true);
        }
        if want_vr {
            self.toggle_vr(ctx);
        }
        if want_private {
            self.tracker.incognito = !self.tracker.incognito;
            self.show_osd(ctx, if self.tracker.incognito { tr("Private mode on") } else { tr("Private mode off") });
        }
        if want_on_top {
            self.toggle_on_top(ctx);
        }
        if want_pip {
            self.toggle_pip(ctx);
        }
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

    /// Files dropped in multi-view: onto an extra slot (or an empty one)
    /// they play there; onto the main slot they replace the main video.
    fn drop_into_multi(&mut self, ctx: &egui::Context, files: Vec<String>) {
        let pos = float_window::pointer_in_window(ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()));
        let target = pos.and_then(|q| self.multi.slot_at(q)).or_else(|| {
            self.multi.layout.leaves().into_iter().find(|(_, c)| *c == crate::split_layout::Content::Empty)
        });
        let Some((slot, _)) = target else {
            self.pending_open.extend(files);
            return;
        };
        let Some(first) = files.into_iter().next() else { return };
        self.load_into_slot(ctx, slot, first);
    }

    /// Turning multi-view off. With one video left it plays on as a single
    /// video, from where it was; with several, they have to be closed first.
    fn exit_multi(&mut self, ctx: &egui::Context) {
        let Some(main) = &self.player else { return };
        match self.multi.exit_plan(main) {
            multiview::Exit::Blocked => {
                self.show_osd(ctx, tr("Several videos are playing. Close the others first; multi-view turns off with one left"));
            }
            multiview::Exit::Main => self.multi.disable(Some(main)),
            multiview::Exit::Pane { path, position, paused } => {
                self.multi.disable(Some(main));
                self.take_over = Some((path.clone(), position, paused));
                self.pending_open.push(path);
            }
        }
    }

    fn load_into_slot(&mut self, ctx: &egui::Context, slot: u32, path: String) {
        let settings = self.tracker.settings.clone();
        match self.multi.load(slot, &path, ctx, &settings, self.tracker.incognito) {
            Ok(true) => {}
            Ok(false) => self.pending_open.push(path),
            Err(e) => self.show_osd(ctx, tf("Couldn't open: {}", &[&e])),
        }
    }

    fn play_index(&mut self, i: usize) {
        if let (Some(player), Some(item)) = (&self.player, self.playlist.items.get(i)) {
            player.open(&item.path);
            self.playlist.select(i);
            self.scroll_to_current = true;
        }
    }

    fn toggle_sidebar(&mut self, ctx: &egui::Context) {
        self.sidebar_open = !self.sidebar_open;
        self.scroll_to_current = self.sidebar_open;
        self.sidebar_reveal_until = ctx.input(|i| i.time) + HIDE_AFTER;
        ctx.request_repaint();
        if !self.sidebar_open {
            self.side_rect = Rect::NOTHING;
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

/// What a lock dialog does to the app once it closes.
type Then = Box<dyn FnOnce(&mut App)>;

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
        let was_pip = self.pip;
        self.handle_input(&ctx);
        self.sync_window_frame(&ctx);
        self.library.hide_history = self.tracker.incognito;
        self.sync_vr(&ctx);
        self.sync_device_volume(&ctx);
        self.flush_open(&ctx);

        let full = ctx.content_rect();
        // Remember where the window is (skip fullscreen/minimized states, and
        // skip the frame PiP exits while the viewport still reports the small rect).
        ctx.input(|i| {
            let vp = i.viewport();
            if !self.pip && !was_pip && vp.fullscreen != Some(true) && vp.minimized != Some(true)
                && let (Some(outer), Some(inner)) = (vp.outer_rect, vp.inner_rect) {
                    let maximized = vp.maximized == Some(true);
                    let prev = self.window_place;
                    self.window_place = Some(if maximized {
                        // Keep the restored size from before maximizing.
                        crate::WindowPlace { maximized: true, ..prev.unwrap_or(crate::WindowPlace::from_rects(outer, inner, true)) }
                    } else {
                        crate::WindowPlace::from_rects(outer, inner, false)
                    });
                }
        });
        let painter = ui.painter().clone();
        let playing = self.player.as_ref().is_some_and(|p| !p.state.idle);
        painter.rect_filled(full, 0.0, if playing { Color32::BLACK } else { theme::bg() });
        // The playlist sidebar floats over the video (the video never resizes);
        // only the chrome (bars, OSD, prompts) moves aside to stay visible.
        let frameless = self.frameless && !self.pip;
        let (now, pointer) = ctx.input(|i| (i.time, i.pointer.hover_pos()));
        let max_side_w = SIDEBAR_W.min(full.width() * 0.5);
        let edge_handle = edge_handle_rect(full);
        let beside_sidebar = pointer.is_some_and(|p| {
            edge_handle.contains(p)
                || (self.side_rect.is_positive()
                    && (self.side_rect.contains(p)
                        || edge_handle.translate(vec2(self.side_rect.left() - full.right(), 0.0)).contains(p)))
        });
        let side_left = self.sidebar_reveal_until - now;
        let show_side = self.sidebar_open
            && (!frameless || beside_sidebar || self.drag_from.is_some() || side_left > 0.0);
        if frameless && show_side && side_left > 0.0 {
            ctx.request_repaint_after_secs(side_left as f32);
        }
        let side_t = ctx.animate_bool_with_time(ui.scope_id().with("sidebar"), show_side, 0.18);
        let side_w = (SIDEBAR_W * side_t).min(max_side_w).round();
        let stage = Rect::from_min_max(full.min, pos2(full.right() - side_w, full.bottom()));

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

        // The window title shows what's playing, except in private mode,
        // where the OS (Dock, taskbar, window switchers) only sees
        // "TinyPlayer".
        let media = if s.idle { String::new() } else { s.title.clone() };
        if media != self.shown_title {
            // New media: show the controls briefly so the user sees what loaded.
            self.last_activity = ctx.input(|i| i.time);
            self.shown_title = media;
        }
        let win_title = if self.shown_title.is_empty() || self.tracker.incognito { "TinyPlayer" } else { self.shown_title.as_str() };
        if win_title != self.window_title {
            self.window_title = win_title.to_string();
            ctx.send_viewport_cmd(ViewportCommand::Title(self.window_title.clone()));
        }

        // ---- Video ----
        // Without a title bar, the video drags the window.
        // A zoomed picture is dragged around instead, and a panorama turned.
        let zoomed = self.view.zoomed() && !self.pip;
        let panorama = self.vr.filter(|_| !self.pip);
        let draggable = self.frameless || zoomed || panorama.is_some();
        let sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
        let surface = ui.interact(full, ui.scope_id().with("surface"), sense);
        if let Some(format) = panorama {
            if surface.dragged() {
                let d = surface.drag_delta();
                self.vr_look.drag(d.x as f64, d.y as f64, full.height() as f64, format.span);
            }
            if surface.hovered() {
                ctx.set_cursor_icon(if surface.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            }
        } else if self.frameless && !zoomed && surface.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        } else if zoomed {
            if surface.dragged() {
                let fit = view::fit_size((s.width as f64, s.height as f64), (full.width() as f64, full.height() as f64));
                let d = surface.drag_delta();
                let scale = self.view.scale();
                self.view.pan_by(d.x as f64 / (fit.0 * scale), d.y as f64 / (fit.1 * scale));
                self.apply_view(&ctx, false);
            }
            if surface.hovered() {
                ctx.set_cursor_icon(if surface.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            }
        }
        // Multi-view lays several videos out; the main one goes in its slot,
        // which shows "add video" while the main player has nothing open.
        let multi = self.multi.on;
        let video_rect = if multi {
            self.multi.main_rect(stage, frameless).unwrap_or(Rect::NOTHING)
        } else {
            full
        };
        let mut main_texture = None;
        if !s.idle && video_rect.width() >= 1.0 && video_rect.height() >= 1.0
            && let (Some(video), Some(render), Some(gl)) = (&mut self.video, &self.render, frame.gl().cloned()) {
                let ppp = ctx.pixels_per_point();
                let px = [(video_rect.width() * ppp).round() as i32, (video_rect.height() * ppp).round() as i32];
                let aspect = px[0].max(1) as f64 / px[1].max(1) as f64;
                let pano = self.vr.filter(|_| !multi).map(|f| Panorama {
                    view: self.vr_look.projection(f, aspect),
                    size: self.vr_look.render_size(f, [s.width as i32, s.height as i32], px[1]),
                });
                match video.update(&gl, frame, render, px, pano) {
                    Ok(texture) if multi => main_texture = Some(texture),
                    Ok(texture) => {
                        painter.image(
                            texture,
                            full,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    Err(e) => self.vr_error = Some(e),
                }
            }
        if multi {
            let now = ctx.input(|i| i.time);
            let chrome = now - self.last_activity < HIDE_AFTER;
            if chrome {
                ctx.request_repaint_after_secs((HIDE_AFTER - (now - self.last_activity)).max(0.05) as f32);
            }
            // The add-video menu lists the first few; a long playlist isn't copied each frame.
            let items: Vec<(String, String)> =
                self.playlist.items.iter().take(multiview::MENU_ITEMS).map(|i| (i.title.clone(), i.path.clone())).collect();
            let gpa = self.get_proc_address.clone();
            // Files being dragged in: show which slot they'll replace.
            self.multi.drop_at = if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                ctx.request_repaint_after_secs(0.05);
                float_window::pointer_in_window(&ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()))
            } else {
                None
            };
            let acts = match &self.player {
                Some(main) => self.multi.show(ui, frame, gpa.as_ref(), stage, main, main_texture, &items, chrome, frameless),
                None => multiview::Actions::default(),
            };
            if let Some(slot) = acts.open_file_for
                && let Some(file) = rfd::FileDialog::new()
                    .add_filter(tr("Media files"), playlist::MEDIA_EXTS)
                    .pick_file()
                {
                    self.load_into_slot(&ctx, slot, file.to_string_lossy().into_owned());
                }
            if let Some((slot, path)) = acts.load {
                self.load_into_slot(&ctx, slot, path);
            }
            if let Some(text) = acts.osd {
                self.show_osd(&ctx, text);
            }
            if acts.exit {
                self.exit_multi(&ctx);
            }
            if acts.back {
                self.multi.disable(self.player.as_ref());
                if let Some(p) = &self.player {
                    p.stop();
                }
                self.open_library();
            }
        }
        // Panes closed by turning multi-view off (by key or by the bar above)
        // stop and free here, in the same frame.
        self.multi.reap(frame.gl().map(|g| g.as_ref()));
        if self.pip && !s.idle {
            let aspect = if s.width > 0 && s.height > 0 { s.width as f32 / s.height as f32 } else { 0.0 };
            self.pip_resize_grips(ui, full, aspect);
        }
        if self.pip && (s.idle || surface.double_clicked()) {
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
            self.sidebar_open = false;
            let mv_idle_in = HIDE_AFTER - (now - self.last_activity);
            let mv_show = mv_idle_in > 0.0 || pointer.is_some_and(|q| q.y < stage.top() + 50.0);
            let mv_tb_alpha = ctx.animate_bool_with_time(ui.scope_id().with("mv_titlebar"), mv_show, 0.15);
            crate::mac_open::set_titlebar_alpha(mv_tb_alpha, true);
            if mv_idle_in > 0.0 {
                ctx.request_repaint_after_secs(mv_idle_in as f32);
            }
        } else if s.idle && self.show_library && !self.library_locked() && self.library.has_folders() {
            crate::mac_open::set_titlebar_alpha(1.0, false);
            self.library.lockable = self.library_lock.is_some();
            match self.library.show(ui, stage) {
                LibAction::Play(path) => self.pending_open.push(path),
                LibAction::PlayAll(paths) => self.play_all(&paths),
                LibAction::AddFolder => self.add_folder_dialog(),
                LibAction::OpenFile => self.open_dialog(),
                LibAction::Settings => self.settings_open = true,
                LibAction::Home => self.show_library = false,
                LibAction::Lock => {
                    self.library_unlocked = false;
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
            let resume_hover = self.resume_prompt.is_some_and(|(_, at)| now - at <= RESUME_PROMPT_SECS);
            let (at_top, at_bottom) = playback_edges(stage, pointer, frameless && resume_hover);
            let bottom_engaged = self.seek_preview.is_some()
                || self.speed_menu
                || self.quick.open
                || (frameless && ctx.is_being_dragged(ui.scope_id().with("vol")));
            let idle_in = HIDE_AFTER - (now - self.last_activity);
            let (top, bottom) = if frameless {
                (at_top, at_bottom || bottom_engaged)
            } else {
                let visible = s.paused || idle_in > 0.0 || at_top || at_bottom || bottom_engaged;
                (visible, visible)
            };
            let top_alpha = ctx.animate_bool_with_time(ui.scope_id().with("top_chrome"), top, 0.15);
            let bottom_alpha = ctx.animate_bool_with_time(ui.scope_id().with("bottom_chrome"), bottom, 0.15);
            crate::mac_open::set_titlebar_alpha(if self.settings_open { 1.0 } else { top_alpha }, true);
            // Lift subtitles above the control bar while it's showing.
            // sub-margin-y is in mpv's 720-line script units; 22 is mpv's default.
            let margin = if bottom { 22 + (BAR_H / stage.height().max(1.0) * 720.0).round() as i32 } else { 22 };
            if margin != self.sub_margin {
                if let Some(p) = &self.player {
                    p.mpv.set_property_string("sub-margin-y", &margin.to_string());
                }
                self.sub_margin = margin;
            }
            if !top && !bottom && (!frameless || (idle_in <= 0.0 && !beside_sidebar)) && surface.hovered() {
                ctx.set_cursor_icon(CursorIcon::None);
            }
            if idle_in > 0.0 && (frameless || !s.paused) {
                ctx.request_repaint_after_secs(idle_in as f32);
            }

            if s.paused && !s.eof && !self.pip && !frameless {
                icons::draw(&painter, Icon::Play, full.center(), 40.0, Color32::from_white_alpha(220));
            }
            if self.pip {
                if bottom_alpha > 0.0 {
                    self.draw_pip_controls(ui, full, bottom_alpha);
                }
            } else if top_alpha > 0.0 {
                let alpha = top_alpha;
                let right_gap = if frameless { WINDOW_CONTROLS_W } else { 16.0 };
                let private = self.tracker.incognito;
                let plays = if private { 0 } else { self.tracker.current_play_count() };
                // The multi-view switch sits at the right end; the tags move left.
                let sw_right = pos2(stage.right() - right_gap, stage.top() + TOP_BAR_Y);
                let (sw_left, flip) = multiview::switch(ui, sw_right, "multi_toggle", false, tr("Multi-view"), alpha, TEXT);
                if flip {
                    self.multi.enable();
                    self.show_osd(&ctx, tr("Multi-view on: click an empty slot to add a video"));
                }
                let right_gap = stage.right() - sw_left + 18.0;
                let local = crate::library_ui::is_local_file(&s.path);
                let buttons = usize::from(self.current_fav.is_some()) + usize::from(local);
                let show_title = frameless || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                let title_right = draw_top_bar(&painter, stage, &s, plays, private, alpha, right_gap, buttons, show_title);
                if frameless {
                    window_controls_alpha = alpha;
                }
                let mut button_x = title_right;
                if let Some(fav) = self.current_fav {
                    if fav_button(ui, stage, button_x, fav, alpha) {
                        let ctx = ui.ctx().clone();
                        self.toggle_favorite(&ctx);
                    }
                    button_x += TITLE_BUTTON_W;
                }
                if local && folder_button(ui, stage, button_x, alpha) {
                    let ctx = ui.ctx().clone();
                    self.show_osd(&ctx, crate::library_ui::reveal_playing(&s.path));
                }
                if back_button(ui, stage, alpha) {
                    // Stopping returns to the library; progress is saved on EndFile.
                    if let Some(p) = &self.player {
                        p.stop();
                    }
                    self.open_library();
                }
            }
            if !self.pip && bottom_alpha > 0.0 {
                self.draw_controls(ui, stage, bottom_alpha);
            }
            if !frameless || bottom {
                self.draw_resume_prompt(ui, stage, now);
            }

            if self.quick.open
                && let Some(player) = &self.player {
                    self.quick.vr = self.vr;
                    self.quick.fov = self.vr_look.fov_degrees();
                    self.quick.sleep = self.sleep.mode();
                    self.quick.sleep_left = self.sleep.left(std::time::Instant::now());
                    let act = self.quick.show(ui, stage, BAR_H, player, &mut self.tracker.settings, self.view);
                    if act.settings_changed {
                        self.tracker.save_settings();
                        player.apply_settings(&self.tracker.settings);
                    }
                    if act.load_subtitle
                        && let Some(file) = rfd::FileDialog::new()
                            .set_title(tr("Load subtitle file"))
                            .add_filter(tr("Subtitles"), &["srt", "ass", "ssa", "vtt", "sub", "sup", "idx"])
                            .pick_file()
                        {
                            let f = file.to_string_lossy().into_owned();
                            let _ = player.mpv.command(&["sub-add", &f, "select"]);
                            self.osd = Some(("SUBTITLE  LOADED".into(), now, OSD_SECS));
                        }
                    if act.more_settings {
                        self.settings_open = true;
                    }
                    if let Some(mode) = act.sleep {
                        self.sleep.set(mode, std::time::Instant::now());
                    }
                    if act.crop_changed {
                        self.apply_crop(&ctx);
                    }
                    if let Some(d) = act.zoom {
                        self.zoom_view(&ctx, d, false);
                    }
                    if act.view_reset {
                        self.reset_view(&ctx, false);
                    }
                    if let Some(format) = act.vr {
                        self.set_vr(&ctx, format, true);
                    }
                }

            // Edge handle: "‹" while paused opens the playlist, "›" closes it.
            let show_handle = !self.pip && if frameless {
                show_side || pointer.is_some_and(|p| edge_handle.contains(p))
            } else {
                self.sidebar_open || s.paused
            };
            let ha = ctx.animate_bool_with_time(ui.scope_id().with("edge_handle"), show_handle, 0.15);
            if ha > 0.0 && self.drag_from.is_none()
                && draw_edge_handle(ui, stage, self.sidebar_open, ha) {
                    self.toggle_sidebar(&ctx);
                }
        }

        // ---- OSD ----
        if let Some((text, at, life)) = &self.osd {
            let now = ctx.input(|i| i.time);
            let age = now - at;
            if age < *life {
                let a = ((life - age) / 0.2).min(1.0) as f32;
                draw_osd(&painter, stage, text, a);
                ctx.request_repaint_after_secs(0.05);
            } else {
                self.osd = None;
            }
        }

        if side_w > 0.5 {
            let side = Rect::from_min_max(pos2(stage.right(), full.top()), full.max);
            self.draw_sidebar(ui, side, side_t);
        } else {
            self.side_rect = Rect::NOTHING;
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
            let stats = *self.settings_stats.get_or_insert_with(|| self.tracker.stats());
            let before = self.tracker.settings.clone();
            let update_status = self.updater.status_text();
            let devices = self.device_volumes.rows();
            let act = settings_panel::show(
                ui,
                full,
                &mut self.panel,
                &mut self.tracker.settings,
                &mut self.tracker.incognito,
                stats,
                self.tracker.store.as_ref(),
                &update_status,
                &devices,
                self.library_lock.is_some(),
            );
            if act.toggle_lock {
                self.lock_dialog = Some(if self.library_lock.is_some() {
                    LockDialog::Disable { password: String::new(), error: false }
                } else {
                    LockDialog::Set { first: String::new(), second: String::new(), error: None }
                });
            }
            if act.clear_library {
                self.lock_dialog = Some(LockDialog::Clear { password: String::new(), error: false });
            }
            if let Some((id, volume)) = act.device_volume {
                self.set_device_volume(&ctx, &id, volume);
            }
            if let Some(id) = act.forget_device
                && self.device_volumes.forget(&id)
                    && let Some(store) = &self.tracker.store {
                        store.remove_device_volume(&id);
                    }
            if act.check_update {
                self.update_check_manual = true;
                self.updater.check(&ctx);
            }
            if act.settings_changed && self.tracker.settings != before {
                self.tracker.save_settings();
                crate::i18n::set_language(&self.tracker.settings.language);
                self.sync_playlist_settings();
                if let Some(p) = &self.player {
                    p.apply_settings(&self.tracker.settings);
                }
            }
            if act.clear_history {
                if let Some(st) = &self.tracker.store {
                    st.clear_history();
                }
                self.settings_stats = None;
                self.recent_dirty = true;
                self.show_osd(&ctx, "HISTORY  CLEARED");
            }
            if act.clear_stats {
                if let Some(st) = &self.tracker.store {
                    st.clear_play_stats();
                }
                self.settings_stats = None;
                self.show_osd(&ctx, "PLAY STATS  CLEARED");
            }
            if act.close {
                self.settings_open = false;
                self.settings_stats = None;
            }
        } else {
            self.settings_stats = None;
        }

        self.lock_dialogs(&ctx, ui.scope_id().with("lock_dialog"));

        // Never in front of a video, unless the viewer asked just now.
        let quiet = s.idle || self.settings_open;
        if self.update_dialog && quiet {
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
                    if self.vr.take().is_some() {
                        player.set_panorama(false, &self.tracker.settings);
                    }
                    self.vr_pending = true;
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
                self.scroll_to_current = true;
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
        if let Some(event) = self.updater.poll(ctx) {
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
        if self.updater.install_on_exit
            && let Some(prepared) = self.updater.take_prepared() {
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

// ---- Controls --------------------------------------------------------------

impl App {
    /// Bottom HUD: full-width precision scrubber matching the video player width,
    /// above a floating obsidian glass control bar (time/volume/speed left, hero transport center, tools right).
    fn draw_controls(&mut self, ui: &mut egui::Ui, chrome: Rect, alpha: f32) {
        let Some(player) = &self.player else { return };
        let s = player.state.clone();
        let painter = ui.painter().clone();
        let a = |c: Color32| c.gamma_multiply(alpha);
        let ctx = ui.ctx().clone();

        // Whisper-quiet ambient vignette at bottom edge.
        let vig = Rect::from_min_max(pos2(chrome.left(), chrome.bottom() - 116.0), chrome.max);
        theme::vertical_gradient(&painter, vig, Color32::TRANSPARENT, theme::scrim((185.0 * alpha) as u8));

        // Floating macOS Liquid Glass control dock spanning across the bottom.
        let margin_x = if chrome.width() > 640.0 { 14.0 } else { 8.0 };
        let bar_w = (chrome.width() - margin_x * 2.0).max(260.0);
        let bar_h = 48.0;
        let bar = Rect::from_min_size(
            pos2(chrome.center().x - bar_w / 2.0, chrome.bottom() - bar_h - 10.0),
            vec2(bar_w, bar_h),
        );
        let bar_radius = 16.0;
        painter.rect_filled(bar, bar_radius, theme::glass((204.0 * alpha) as u8));
        painter.rect_stroke(bar, bar_radius, Stroke::new(0.5, Color32::from_white_alpha((44.0 * alpha) as u8)), StrokeKind::Inside);

        let mut osd: Option<String> = None;
        let mut want_prev = false;
        let mut want_next = false;
        let mut want_stop = false;
        let mut open_settings = false;
        let mut toggle_list = false;
        let mut want_pip = false;

        let full_top = chrome.top();

        // ---- Full-width precision scrubber matching the video player width ----
        let line_y = bar.top() - 10.0;
        let cur = self.seek_preview.map_or(s.position, |f| f * s.duration);
        let track = Rect::from_min_max(pos2(chrome.left(), line_y - 9.0), pos2(chrome.right(), line_y + 9.0));
        if s.duration > 0.0 && track.width() > 12.0 {
            let tresp = ui.interact(track, ui.scope_id().with("track"), Sense::click_and_drag());
            let hot = tresp.hovered() || tresp.dragged();
            let thick = if hot { 6.0 } else { 3.5 };
            let at = |f: f64| track.left() + (f.clamp(0.0, 1.0) as f32) * track.width();
            let seg = |from: f32, to: f32, c: Color32| {
                if to > from {
                    let r = Rect::from_min_max(pos2(from, line_y - thick / 2.0), pos2(to, line_y + thick / 2.0));
                    painter.rect_filled(r, 0.0, a(c));
                }
            };
            let frac = cur / s.duration;
            seg(track.left(), track.right(), Color32::from_white_alpha(62));
            seg(track.left(), at(s.cached_until / s.duration), Color32::from_white_alpha(105));
            seg(track.left(), at(frac), Color32::WHITE);
            if let Some(a_pos) = self.ab.a {
                let ax = at(a_pos / s.duration);
                if let Some(b_pos) = self.ab.b {
                    seg(ax, at(b_pos / s.duration), AB_COLOR);
                }
                for t in [Some(a_pos), self.ab.b].into_iter().flatten() {
                    let x = at(t / s.duration);
                    painter.line_segment([pos2(x, line_y - 6.0), pos2(x, line_y + 6.0)], Stroke::new(2.0, a(AB_COLOR)));
                }
            }
            knob(&painter, pos2(at(frac), line_y), if hot { 6.5 } else { 5.0 }, alpha);

            for t in self.marks.chapters.iter().map(|c| c.time).filter(|t| *t > 0.0) {
                let x = at(t / s.duration);
                painter.line_segment([pos2(x, line_y - 2.5), pos2(x, line_y + 2.5)], Stroke::new(1.5, a(Color32::from_black_alpha(190))));
            }
            for b in &self.marks.bookmarks {
                painter.circle_filled(pos2(at(b.time / s.duration), line_y), 3.2, a(BOOKMARK_COLOR));
            }

            let pointer_frac = tresp
                .hover_pos()
                .or(tresp.interact_pointer_pos())
                .map(|p| ((p.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64);
            if let Some(f) = pointer_frac {
                if hot {
                    let time = fmt_time(f * s.duration);
                    let label = match self.marks.chapter_at(f * s.duration) {
                        Some(i) => format!("{}  {time}", self.marks.chapters[i].title),
                        None => time,
                    };
                    let g = painter.layout_no_wrap(label, FontId::monospace(11.0), TEXT);
                    let x = clamp_inside(at(f), track.left() + g.size().x / 2.0 + 6.0, track.right() - g.size().x / 2.0 - 6.0);
                    let r = Rect::from_center_size(pos2(x, line_y - 22.0), g.size() + vec2(14.0, 8.0));
                    painter.rect_filled(r, 8.0, theme::glass(236));
                    painter.rect_stroke(r, 8.0, theme::glass_stroke(), StrokeKind::Inside);
                    painter.galley(r.min + vec2(7.0, 4.0), g, TEXT);
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                    if let Some(tex) = self.hover_thumbs.lookup(&s.path, f * s.duration, s.duration) {
                        let size = tex.size_vec2() * (HOVER_THUMB_W / tex.size_vec2().x);
                        let half = size.x / 2.0 + 6.0;
                        let tx = clamp_inside(at(f), track.left() + half, track.right() - half);
                        let thumb = Rect::from_center_size(pos2(tx, r.top() - 8.0 - size.y / 2.0), size);
                        painter.image(tex.id(), thumb, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        painter.rect_stroke(thumb, 6.0, Stroke::new(1.0, Color32::from_white_alpha(80)), StrokeKind::Outside);
                    }
                }
                if tresp.dragged() {
                    self.seek_preview = Some(f);
                    player.seek_to(f * s.duration, false);
                }
                if tresp.drag_stopped() || tresp.clicked() {
                    self.seek_preview = None;
                    player.seek_to(f * s.duration, true);
                    osd = Some(format!("SEEK  {}", fmt_time(f * s.duration)));
                }
            }
        }

        // ---- 3-zone controls inside the floating bar ----
        let cy = bar.center().y;
        let button = |ui: &mut egui::Ui, center: egui::Pos2, id: &str, icon: Icon, size: f32, enabled: bool| -> bool {
            let rect = Rect::from_center_size(center, vec2(30.0, 30.0));
            let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click());
            let hovered = enabled && resp.hovered();
            if hovered {
                painter.circle_filled(center, 14.0, Color32::from_white_alpha((26.0 * alpha) as u8));
            }
            let color = if !enabled {
                TEXT_3
            } else if hovered {
                Color32::WHITE
            } else {
                Color32::from_white_alpha(210)
            };
            icons::draw(&painter, icon, center, size, a(color));
            if hovered {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            enabled && resp.clicked()
        };

        // ---- Left zone: timecode + volume + speed pill ----
        let mut lx = bar.left() + 14.0;
        let cur_g = painter.layout_no_wrap(fmt_time(cur), FontId::monospace(11.5), a(TEXT));
        let cur_w = cur_g.size().x;
        painter.galley(pos2(lx, cy - cur_g.size().y / 2.0), cur_g, TEXT);
        lx += cur_w;
        if bar.width() >= 580.0 {
            let dur_g = painter.layout_no_wrap(format!(" / {}", fmt_time(s.duration)), FontId::monospace(11.5), a(TEXT_2));
            let dur_w = dur_g.size().x;
            painter.galley(pos2(lx, cy - dur_g.size().y / 2.0), dur_g, TEXT_2);
            lx += dur_w;
        }
        lx += 12.0;

        let vol_icon = if s.muted || s.volume <= 0.0 { Icon::Muted } else { Icon::Volume };
        if button(ui, pos2(lx + 14.0, cy), "mute", vol_icon, 16.0, true) {
            player.toggle_mute();
        }
        lx += 30.0;
        if bar.width() >= 760.0 {
            let vol = Rect::from_min_size(pos2(lx, cy - 10.0), vec2(66.0, 20.0));
            let vresp = ui.interact(vol, ui.scope_id().with("vol"), Sense::click_and_drag());
            let vol_frac = if s.muted { 0.0 } else { (s.volume / 100.0).clamp(0.0, 1.0) as f32 };
            let vx = vol.left() + vol_frac * vol.width();
            painter.rect_filled(Rect::from_min_max(pos2(vol.left(), cy - 1.75), pos2(vol.right(), cy + 1.75)), 1.75, a(Color32::from_white_alpha(55)));
            if vx > vol.left() {
                painter.rect_filled(Rect::from_min_max(pos2(vol.left(), cy - 1.75), pos2(vx, cy + 1.75)), 1.75, a(Color32::WHITE));
            }
            knob(&painter, pos2(vx, cy), if vresp.hovered() || vresp.dragged() { 5.5 } else { 4.5 }, alpha);
            if let Some(p) = vresp.interact_pointer_pos()
                && (vresp.dragged() || vresp.clicked()) {
                    let v = ((p.x - vol.left()) / vol.width()).clamp(0.0, 1.0) as f64 * 100.0;
                    player.set_volume(v);
                    osd = Some(format!("VOLUME  {}%", v.round()));
                }
            if vresp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            lx += 78.0;
        } else {
            lx += 6.0;
        }

        // Speed pill (quiet frosted glass)
        let pill = Rect::from_min_size(pos2(lx, cy - 11.5), vec2(52.0, 23.0));
        let presp = ui.interact(pill, ui.scope_id().with("speed"), Sense::click()).on_hover_text(tr("Speed"));
        let speed_active = self.speed_menu || (s.speed - 1.0).abs() >= 0.01;
        painter.rect_filled(
            pill,
            11.5,
            Color32::from_white_alpha(((if speed_active { 42.0 } else if presp.hovered() { 26.0 } else { 14.0 }) * alpha) as u8),
        );
        painter.rect_stroke(
            pill,
            11.5,
            Stroke::new(0.5, Color32::from_white_alpha(((if speed_active || presp.hovered() { 58.0 } else { 26.0 }) * alpha) as u8)),
            StrokeKind::Inside,
        );
        let label = if (s.speed - 1.0).abs() < 0.01 { "1.0×".to_string() } else { fmt_speed(s.speed) };
        painter.text(pill.center(), Align2::CENTER_CENTER, label, FontId::monospace(11.0), a(if presp.hovered() || speed_active { Color32::WHITE } else { TEXT }));
        if presp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if presp.clicked() {
            self.speed_menu = !self.speed_menu;
        }

        // ---- Center zone: hero transport cluster ----
        let cx = bar.center().x;
        if bar.width() >= 540.0 && button(ui, pos2(cx - 72.0, cy), "stop", Icon::Stop, 14.0, true) {
            want_stop = true;
        }
        if button(ui, pos2(cx - 38.0, cy), "prev", Icon::Prev, 15.0, self.playlist.has_prev()) {
            want_prev = true;
        }
        // QuickTime-style pure white Play / Pause transport icon
        let pp_rect = Rect::from_center_size(pos2(cx, cy), vec2(36.0, 36.0));
        let pp_resp = ui.interact(pp_rect, ui.scope_id().with("pp"), Sense::click());
        let pp_hot = pp_resp.hovered();
        if pp_hot {
            painter.circle_filled(pp_rect.center(), 16.5, Color32::from_white_alpha((32.0 * alpha) as u8));
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let pp_icon = if s.paused || s.eof { Icon::Play } else { Icon::Pause };
        let icon_pos = if matches!(pp_icon, Icon::Play) { pp_rect.center() + vec2(1.0, 0.0) } else { pp_rect.center() };
        icons::draw(&painter, pp_icon, icon_pos, 20.0, Color32::WHITE.gamma_multiply(alpha));
        if pp_resp.clicked() {
            player.toggle_pause();
        }
        if button(ui, pos2(cx + 38.0, cy), "next", Icon::Next, 15.0, self.playlist.has_next()) {
            want_next = true;
        }

        // ---- Right zone: CC, playlist, quick panel, pip, fullscreen ----
        let mut rx = bar.right() - 26.0;
        let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if button(ui, pos2(rx, cy), "fs", if fs { Icon::ExitFullscreen } else { Icon::Fullscreen }, 15.0, true) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fs));
        }
        rx -= 34.0;
        if bar.width() >= WIDE_BAR {
            if button(ui, pos2(rx, cy), "pip", Icon::PictureInPicture, 16.0, true) {
                want_pip = true;
            }
            rx -= 34.0;
        }
        // Quick panel button (macOS Control Center inverted white active pill)
        let qp_c = pos2(rx, cy);
        if self.quick.open {
            let qr = ui.interact(Rect::from_center_size(qp_c, vec2(30.0, 30.0)), ui.scope_id().with("settings"), Sense::click());
            painter.circle_filled(qp_c, 14.0, Color32::WHITE.gamma_multiply(alpha));
            icons::draw(&painter, Icon::Settings, qp_c, 15.5, Color32::from_rgb(0x16, 0x16, 0x18).gamma_multiply(alpha));
            if qr.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if qr.clicked() {
                open_settings = true;
            }
        } else if button(ui, qp_c, "settings", Icon::Settings, 16.0, true) {
            open_settings = true;
        }
        rx -= 34.0;
        let pl_c = pos2(rx, cy);
        if self.sidebar_open {
            let pr = ui.interact(Rect::from_center_size(pl_c, vec2(30.0, 30.0)), ui.scope_id().with("playlist"), Sense::click());
            painter.circle_filled(pl_c, 14.0, Color32::WHITE.gamma_multiply(alpha));
            icons::draw(&painter, Icon::List, pl_c, 15.5, Color32::from_rgb(0x16, 0x16, 0x18).gamma_multiply(alpha));
            if pr.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if pr.clicked() {
                toggle_list = true;
            }
        } else if button(ui, pl_c, "playlist", Icon::List, 16.0, true) {
            toggle_list = true;
        }
        rx -= 44.0;
        if bar.width() >= 580.0 {
            let cc = Rect::from_center_size(pos2(rx, cy), vec2(48.0, 24.0));
            let ccresp = ui.interact(cc, ui.scope_id().with("cc"), Sense::click());
            if ccresp.hovered() {
                painter.rect_filled(cc, 12.0, Color32::from_white_alpha((18.0 * alpha) as u8));
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            painter.text(cc.center(), Align2::CENTER_CENTER, tr("Subtitles"), FontId::proportional(11.5), a(if ccresp.hovered() { ACCENT } else { TEXT_2 }));
            if ccresp.clicked() {
                player.cycle_subtitles();
                osd = Some("SUBTITLE  NEXT".into());
            }
        }

        // Speed menu, opening upward from the pill.
        if self.speed_menu {
            let speeds: Vec<f64> = crate::player::SPEEDS.iter().rev().copied().collect();
            let item_h = ((pill.top() - full_top - 24.0) / speeds.len() as f32).clamp(18.0, 26.0);
            let menu = Rect::from_min_size(
                pos2(pill.center().x - 38.0, pill.top() - 10.0 - item_h * speeds.len() as f32 - 8.0),
                vec2(76.0, item_h * speeds.len() as f32 + 8.0),
            );
            painter.rect_filled(menu, 10.0, theme::glass(244));
            painter.rect_stroke(menu, 10.0, theme::glass_stroke(), StrokeKind::Inside);
            let _blocker = ui.interact(menu, ui.scope_id().with("speed_menu"), Sense::click());
            for (i, sp) in speeds.iter().enumerate() {
                let r = Rect::from_min_size(pos2(menu.left() + 4.0, menu.top() + 4.0 + i as f32 * item_h), vec2(68.0, item_h));
                let resp = ui.interact(r, ui.scope_id().with(("speed_item", i)), Sense::click());
                let on = (sp - s.speed).abs() < 0.01;
                if on {
                    painter.rect_filled(r, 6.0, theme::accent_alpha(34));
                } else if resp.hovered() {
                    painter.rect_filled(r, 6.0, Color32::from_white_alpha(16));
                }
                if resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                painter.text(r.center(), Align2::CENTER_CENTER, fmt_speed(*sp), FontId::monospace(11.5), if on { ACCENT } else { TEXT });
                if resp.clicked() {
                    player.set_speed(*sp);
                    osd = Some(format!("SPEED  {}", fmt_speed(*sp)));
                    self.speed_menu = false;
                }
            }
            let clicked_outside = ctx.input(|i| i.pointer.any_click())
                && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !menu.contains(p) && !pill.contains(p));
            if clicked_outside {
                self.speed_menu = false;
            }
        }

        if let Some(t) = osd {
            self.show_osd(&ctx, t);
        }
        if open_settings {
            self.quick.toggle();
        }
        if toggle_list {
            self.toggle_sidebar(&ctx);
        }
        if want_stop
            && let Some(p) = &self.player {
                p.stop();
            }
        if want_prev {
            self.play_prev(&ctx);
        }
        if want_next {
            self.play_next(&ctx);
        }
        if want_pip {
            self.toggle_pip(&ctx);
        }
    }

    /// Picture-in-picture only has room for play/pause and the way back.
    fn draw_pip_controls(&mut self, ui: &mut egui::Ui, full: Rect, alpha: f32) {
        let Some(player) = &self.player else { return };
        let painter = ui.painter().clone();
        painter.rect_filled(full, 0.0, theme::scrim((90.0 * alpha) as u8));
        let color = Color32::WHITE.gamma_multiply(alpha);

        let play = Rect::from_center_size(full.center(), vec2(48.0, 48.0));
        let resp = ui.interact(play, ui.scope_id().with("pip_play"), Sense::click());
        let paused = player.state.paused || player.state.eof;
        icons::draw(&painter, if paused { Icon::Play } else { Icon::Pause }, play.center(), 30.0, color);
        if resp.clicked() {
            player.toggle_pause();
        }

        let back = Rect::from_center_size(pos2(full.right() - 22.0, full.top() + 22.0), vec2(32.0, 32.0));
        let resp = ui.interact(back, ui.scope_id().with("pip_back"), Sense::click());
        icons::draw(&painter, Icon::PictureInPicture, back.center(), 18.0, color);
        if resp.clicked() {
            self.toggle_pip(ui.ctx());
        }
    }

    /// "Last watched 12:40  Resume Enter  Start over", above the control bar.
    fn draw_resume_prompt(&mut self, ui: &mut egui::Ui, full: Rect, now: f64) {
        let Some((pos, shown_at)) = self.resume_prompt else { return };
        let age = now - shown_at;
        ui.ctx().request_repaint_after_secs(0.25);
        let p = ui.painter().clone();
        let a = ((RESUME_PROMPT_SECS - age) / 0.3).min(1.0) as f32;

        let msg = tf("Stopped at {}", &[&fmt_time(pos)]);
        let font = FontId::proportional(12.0);
        let mg = p.layout_no_wrap(msg, FontId::monospace(11.5), TEXT.gamma_multiply(a));
        let rg = p.layout_no_wrap(tr("Resume  Enter").into(), font.clone(), Color32::from_rgb(0x05, 0x07, 0x0B));
        let sg = p.layout_no_wrap(tr("Start over").into(), font.clone(), TEXT_2);
        let h = 36.0;
        let btn_w = rg.size().x + 18.0;
        let w = 24.0 + mg.size().x + 14.0 + btn_w + 14.0 + sg.size().x + 16.0;
        let rect = Rect::from_min_size(pos2(full.left() + 20.0, full.bottom() - BAR_H - 18.0 - h), vec2(w, h));
        p.rect_filled(rect, 18.0, theme::glass((232.0 * a) as u8));
        p.rect_stroke(rect, 18.0, Stroke::new(1.0, Color32::from_white_alpha((30.0 * a) as u8)), StrokeKind::Inside);

        let cy = rect.center().y;
        p.circle_filled(pos2(rect.left() + 14.0, cy), 3.0, ACCENT.gamma_multiply(a));
        let mut x = rect.left() + 24.0;
        p.galley(pos2(x, cy - mg.size().y / 2.0), mg.clone(), TEXT);
        x += mg.size().x + 14.0;

        let resume_r = Rect::from_min_size(pos2(x, cy - 12.0), vec2(btn_w, 24.0));
        let rr = ui.interact(resume_r, ui.scope_id().with("resume_yes"), Sense::click());
        let rbg = if rr.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.14) } else { ACCENT };
        p.rect_filled(resume_r, 12.0, rbg.gamma_multiply(a));
        p.text(resume_r.center(), Align2::CENTER_CENTER, tr("Resume  Enter"), font.clone(), Color32::WHITE.gamma_multiply(a));
        x += btn_w + 14.0;

        let start_r = Rect::from_min_size(pos2(x, cy - 12.0), vec2(sg.size().x, 24.0));
        let sr = ui.interact(start_r, ui.scope_id().with("resume_no"), Sense::click());
        let sc = if sr.hovered() { TEXT } else { TEXT_2 };
        p.text(pos2(x, cy), Align2::LEFT_CENTER, tr("Start over"), font, sc.gamma_multiply(a));

        if rr.hovered() || sr.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if rr.clicked() {
            if let Some(player) = &self.player {
                player.seek_to(pos, true);
            }
            self.resume_prompt = None;
            let ctx = ui.ctx().clone();
            self.show_osd(&ctx, format!("RESUME  {}", fmt_time(pos)));
        } else if sr.clicked() {
            self.resume_prompt = None;
        }
    }
}

/// Clamps `x` into `[lo, hi]`, or centers it when the item is wider than the track.
fn clamp_inside(x: f32, lo: f32, hi: f32) -> f32 {
    if lo <= hi { x.clamp(lo, hi) } else { (lo + hi) * 0.5 }
}

/// Picture-in-picture window size: fits the video, longest side `side`.
fn pip_size(width: i64, height: i64, side: f32) -> egui::Vec2 {
    let aspect = if width > 0 && height > 0 { width as f32 / height as f32 } else { 16.0 / 9.0 };
    let size = if aspect >= 1.0 {
        vec2(side, side / aspect)
    } else {
        vec2(side * aspect, side)
    };
    size.max(PIP_MIN_SIZE.into()).round()
}

/// Shrinks `size` to leave `PIP_MARGIN` around it on the screen.
fn pip_fit(size: egui::Vec2, monitor: egui::Vec2) -> egui::Vec2 {
    let room = monitor - vec2(PIP_MARGIN, PIP_MARGIN) * 2.0;
    (size * (room.x / size.x).min(room.y / size.y).min(1.0)).round()
}

/// Crisp white scrubber knob with subtle ambient shadow ring.
fn knob(p: &egui::Painter, c: egui::Pos2, r: f32, alpha: f32) {
    p.circle_filled(c, r, Color32::WHITE.gamma_multiply(alpha));
    p.circle_stroke(c, r, Stroke::new(1.0, Color32::from_black_alpha((110.0 * alpha) as u8)));
}

/// Room each button after the title takes.
const TITLE_BUTTON_W: f32 = 26.0;

/// Folder button after the title: shows the playing file in Finder or
/// Explorer (local files only).
fn folder_button(ui: &mut egui::Ui, stage: Rect, left: f32, alpha: f32) -> bool {
    let r = Rect::from_center_size(pos2(left + 16.0, stage.top() + TOP_BAR_Y), vec2(26.0, 26.0));
    let resp = ui.interact(r, ui.scope_id().with("player_reveal"), Sense::click());
    let c = if resp.hovered() { ACCENT } else { TEXT_2 };
    icons::draw(ui.painter(), Icon::Folder, r.center(), 10.0, c.gamma_multiply(alpha));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tf("Show in folder ({}E)", &[&theme::CMD])).clicked()
}

/// Star right after the title (only for files in the library).
fn fav_button(ui: &mut egui::Ui, stage: Rect, title_right: f32, fav: bool, alpha: f32) -> bool {
    let r = Rect::from_center_size(pos2(title_right + 16.0, stage.top() + TOP_BAR_Y), vec2(26.0, 26.0));
    let resp = ui.interact(r, ui.scope_id().with("player_fav"), Sense::click());
    let gold = Color32::from_rgb(0xFF, 0xD6, 0x0A);
    let c = if fav { gold } else if resp.hovered() { Color32::WHITE } else { TEXT_2 };
    icons::draw(ui.painter(), if fav { Icon::StarFilled } else { Icon::Star }, r.center(), 15.0, c.gamma_multiply(alpha));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(if fav { tr("Unfavorite (Ctrl+D)") } else { tr("Favorite (Ctrl+D)") }).clicked()
}

fn playback_edges(stage: Rect, pointer: Option<egui::Pos2>, resume_prompt: bool) -> (bool, bool) {
    let Some(p) = pointer.filter(|p| stage.contains(*p)) else { return (false, false) };
    let bottom_height = BAR_H + if resume_prompt { 58.0 } else { 30.0 };
    (p.y < stage.top() + 50.0, p.y > stage.bottom() - bottom_height)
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

    /// "‹ Library" floating glass pill at the top-left of the player.
fn back_button(ui: &mut egui::Ui, stage: Rect, alpha: f32) -> bool {
    let r = Rect::from_center_size(pos2(stage.left() + 12.0 + 39.0, stage.top() + TOP_BAR_Y), vec2(78.0, 28.0));
    let resp = ui.interact(r, ui.scope_id().with("back_to_library"), Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    let c = Color32::WHITE;
    p.rect_filled(r, 14.0, if hovered { Color32::from_white_alpha((44.0 * alpha) as u8) } else { theme::glass((165.0 * alpha) as u8) });
    p.rect_stroke(
        r,
        14.0,
        Stroke::new(0.5, Color32::from_white_alpha(((if hovered { 64.0 } else { 40.0 }) * alpha) as u8)),
        StrokeKind::Inside,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let cy = r.center().y;
    let x = r.left() + 15.0;
    let st = Stroke::new(1.6, c.gamma_multiply(alpha));
    p.line_segment([pos2(x + 3.5, cy - 5.0), pos2(x - 1.5, cy)], st);
    p.line_segment([pos2(x - 1.5, cy), pos2(x + 3.5, cy + 5.0)], st);
    p.text(pos2(x + 11.0, cy), Align2::LEFT_CENTER, tr("Library"), FontId::proportional(12.5), c.gamma_multiply(alpha));
    resp.clicked()
}

/// Everything in the player's top bar (back button, title, tags, the
/// multi-view switch) is centered on this line below the stage's top.
const TOP_BAR_Y: f32 = 24.0;

#[allow(clippy::too_many_arguments)]
fn draw_top_bar(
    p: &egui::Painter,
    full: Rect,
    s: &crate::player::State,
    plays: i64,
    private: bool,
    alpha: f32,
    right_gap: f32,
    buttons: usize,
    show_title: bool,
) -> f32 {
    let a = |c: Color32| c.gamma_multiply(alpha);
    let band = Rect::from_min_max(full.min, pos2(full.right(), full.top() + 64.0));
    theme::vertical_gradient(p, band, theme::scrim((140.0 * alpha) as u8), Color32::TRANSPARENT);
    let y = full.top() + TOP_BAR_Y;

    let mut tags: Vec<(String, bool)> = Vec::new();
    if private {
        tags.push(("PRIVATE".into(), false));
    }
    if plays > 0 {
        tags.push((format!("PLAYED {plays}×"), false));
    }
    if !s.codec.is_empty() {
        tags.push((s.codec.clone(), false));
    }
    if s.height > 0 {
        tags.push((format!("{}P", s.height), false));
    }
    let is_hw = !s.hwdec.is_empty();
    tags.push((
        if is_hw { format!("HW · {}", s.hwdec.to_uppercase()) } else { "SW".into() },
        is_hw,
    ));

    let mut x = full.right() - right_gap;
    let font = FontId::proportional(10.5);
    for (t, green_dot) in tags.iter().rev() {
        let g = p.layout_no_wrap(t.clone(), font.clone(), a(Color32::from_white_alpha(205)));
        let dot_w = if *green_dot { 10.0 } else { 0.0 };
        let pw = g.size().x + 16.0 + dot_w;
        let pill = Rect::from_min_size(pos2(x - pw, y - 10.5), vec2(pw, 21.0));
        p.rect_filled(pill, 10.5, theme::glass((152.0 * alpha) as u8));
        p.rect_stroke(pill, 10.5, Stroke::new(0.5, Color32::from_white_alpha((38.0 * alpha) as u8)), StrokeKind::Inside);
        if *green_dot {
            p.circle_filled(pos2(pill.left() + 10.0, y), 2.8, Color32::from_rgb(0x30, 0xD1, 0x58).gamma_multiply(alpha));
        }
        p.galley(pos2(pill.left() + 8.0 + dot_w, y - g.size().y / 2.0), g, TEXT);
        x = pill.left() - 6.0;
    }

    if !show_title {
        return full.left() + 94.0;
    }
    let title_left = full.left() + 100.0;
    let reserve = 14.0 + TITLE_BUTTON_W * buttons as f32;
    let max_title_w = (x - reserve - title_left).max(20.0);
    let title = elide(p, &s.title, FontId::proportional(13.0), max_title_w);
    let r = p.text(pos2(title_left, y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), a(Color32::WHITE));
    r.right()
}

fn draw_osd(p: &egui::Painter, full: Rect, text: &str, alpha: f32) {
    let font = FontId::proportional(12.5);
    let galley = p.layout_no_wrap(text.to_string(), font, Color32::WHITE.gamma_multiply(alpha));
    let size = galley.size() + vec2(28.0, 14.0);
    let rect = Rect::from_center_size(pos2(full.center().x, full.top() + 62.0), size);
    let radius = rect.height() / 2.0;
    p.rect_filled(rect, radius, theme::glass((214.0 * alpha) as u8));
    p.rect_stroke(rect, radius, Stroke::new(0.5, Color32::from_white_alpha((44.0 * alpha) as u8)), StrokeKind::Inside);
    p.galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

enum UpdateAction {
    Download,
    Later,
    Skip(String),
    Cancel,
    Restart,
    Close,
}

enum EmptyAction {
    None,
    Open,
    AddFolder,
    Library,
    Recent(String),
    Settings,
}

fn draw_empty_state(ui: &mut egui::Ui, full: Rect, recent: &[Entry], has_library: bool) -> EmptyAction {
    let p = ui.painter().clone();
    // The "Continue watching" shelf needs room below the card (188) for its
    // heading and cards (148), plus the gear above and the hint below.
    const CARD_H: f32 = 188.0;
    const SHELF_H: f32 = 148.0;
    const HINT_H: f32 = 36.0;
    let show_cards = !recent.is_empty() && full.height() >= CARD_H + SHELF_H + HINT_H + 60.0;
    let shelf_h = if show_cards { SHELF_H } else { 0.0 };
    let c = full.center() - vec2(0.0, shelf_h / 2.0 - 8.0);

    // Spacious Apple welcome card.
    let card_w = 560.0f32.min(full.width() - 48.0);
    let frame = Rect::from_center_size(c - vec2(0.0, 12.0), vec2(card_w, CARD_H));
    p.rect_filled(frame, 20.0, theme::panel());
    p.rect_stroke(frame, 20.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);

    let badge = Rect::from_center_size(pos2(frame.center().x, frame.top() + 48.0), vec2(52.0, 52.0));
    p.rect_filled(badge, 15.0, theme::surface());
    p.rect_stroke(badge, 15.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
    icons::draw(&p, Icon::Play, badge.center() + vec2(1.5, 0.0), 22.0, theme::text());

    p.text(pos2(frame.center().x, frame.top() + 98.0), Align2::CENTER_CENTER, tr("Drop media files here"), FontId::proportional(16.0), theme::text());

    // Primary Apple Blue & secondary neutral pill buttons.
    let btn_y = frame.top() + 144.0;
    let open_rect = Rect::from_center_size(pos2(c.x - 84.0, btn_y), vec2(152.0, 32.0));
    let resp = ui.interact(open_rect, ui.scope_id().with("open"), Sense::click());
    let open_bg = if resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.14) } else { ACCENT };
    p.rect_filled(open_rect, 16.0, open_bg);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let shortcut = format!("{}O", theme::CMD);
    p.text(open_rect.center(), Align2::CENTER_CENTER, tf("Open file  {}", &[&shortcut]), FontId::proportional(12.5), Color32::WHITE);

    let lib_rect = Rect::from_center_size(pos2(c.x + 84.0, btn_y), vec2(152.0, 32.0));
    let lresp = ui.interact(lib_rect, ui.scope_id().with("add_folder"), Sense::click());
    p.rect_filled(lib_rect, 16.0, if lresp.hovered() { theme::tint(24) } else { theme::surface() });
    p.rect_stroke(lib_rect, 16.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
    if lresp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    p.text(
        lib_rect.center(),
        Align2::CENTER_CENTER,
        if has_library { tr("Open library") } else { tr("+ Create library") },
        FontId::proportional(12.5),
        theme::text(),
    );

    let mut action = if resp.clicked() {
        EmptyAction::Open
    } else if lresp.clicked() {
        if has_library { EmptyAction::Library } else { EmptyAction::AddFolder }
    } else {
        EmptyAction::None
    };

    // Settings button, top-right corner pill.
    let gear = Rect::from_center_size(pos2(full.right() - 24.0, full.top() + 22.0), vec2(28.0, 28.0));
    let gresp = ui.interact(gear, ui.scope_id().with("empty_settings"), Sense::click());
    p.circle_filled(gear.center(), 14.0, if gresp.hovered() { theme::tint(24) } else { theme::panel() });
    p.circle_stroke(gear.center(), 14.0, Stroke::new(0.5, theme::line()));
    icons::draw(&p, Icon::Settings, gear.center(), 14.5, if gresp.hovered() { theme::text() } else { theme::text_2() });
    if gresp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if gresp.clicked() {
        action = EmptyAction::Settings;
    }

    // Apple TV "Up Next" horizontal poster cards shelf.
    let mut content_bottom = frame.bottom();
    if show_cards {
        // As many cards as fit side by side, up to every recent entry.
        let shelf_w = 900.0f32.min(full.width() - 48.0);
        let gap = 12.0;
        let cols = (((shelf_w + gap) / (150.0 + gap)).floor() as usize).clamp(1, recent.len());
        let item_w = ((shelf_w - gap * (cols as f32 - 1.0)) / cols as f32).min(200.0);
        let row_w = item_w * cols as f32 + gap * (cols as f32 - 1.0);
        let row_left = c.x - row_w / 2.0;
        let top_y = frame.bottom() + 28.0;
        p.text(pos2(row_left + 2.0, top_y), Align2::LEFT_CENTER, tr("Continue watching"), FontId::proportional(13.0), theme::text());
        let thumb_h = 74.0;
        let card_y = top_y + 18.0;
        content_bottom = card_y + thumb_h + 40.0;
        for (i, e) in recent.iter().take(cols).enumerate() {
            let x = row_left + i as f32 * (item_w + gap);
            let card = Rect::from_min_size(pos2(x, card_y), vec2(item_w, thumb_h + 40.0));
            let thumb = Rect::from_min_size(card.min, vec2(item_w, thumb_h));
            let r = ui.interact(card, ui.scope_id().with(("recent", i)), Sense::click());
            let hovered = r.hovered();
            // Poster backdrop
            p.rect_filled(thumb, 12.0, theme::panel());
            p.rect_stroke(thumb, 12.0, Stroke::new(if hovered { 1.5 } else { 0.5 }, if hovered { ACCENT } else { theme::line() }), StrokeKind::Inside);
            if hovered {
                p.circle_filled(thumb.center(), 15.0, Color32::from_white_alpha(230));
                icons::draw(&p, Icon::Play, thumb.center() + vec2(1.0, 0.0), 14.0, Color32::from_rgb(0x16, 0x16, 0x18));
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            } else {
                icons::draw(&p, Icon::Play, thumb.center() + vec2(1.0, 0.0), 16.0, theme::text_3());
            }
            // Duration badge
            let dur_g = p.layout_no_wrap(fmt_time(e.duration), FontId::monospace(10.0), Color32::from_white_alpha(220));
            let badge_r = Rect::from_min_size(thumb.right_bottom() - dur_g.size() - vec2(12.0, 11.0), dur_g.size() + vec2(8.0, 4.0));
            p.rect_filled(badge_r, 5.0, Color32::from_black_alpha(145));
            p.galley(badge_r.min + vec2(4.0, 2.0), dur_g, Color32::WHITE);
            // Crisp white Apple TV progress bar
            let frac = if e.duration > 0.0 { (e.position / e.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
            let bar_bg = Rect::from_min_max(pos2(thumb.left() + 8.0, thumb.bottom() - 5.0), pos2(thumb.right() - 8.0, thumb.bottom() - 2.0));
            p.rect_filled(bar_bg, 1.5, theme::tint(40));
            if frac > 0.0 {
                let bar_fg = Rect::from_min_max(bar_bg.min, pos2(bar_bg.left() + frac * bar_bg.width(), bar_bg.max.y));
                p.rect_filled(bar_fg, 1.5, if theme::is_light() { ACCENT } else { Color32::WHITE });
            }
            // Title + position below thumbnail
            let title = elide(&p, &e.title, FontId::proportional(12.0), item_w - 4.0);
            p.text(pos2(card.left() + 2.0, thumb.bottom() + 14.0), Align2::LEFT_CENTER, title, FontId::proportional(12.0), theme::text());
            let sub = format!("{} / {}", fmt_time(e.position), fmt_time(e.duration));
            p.text(pos2(card.left() + 2.0, thumb.bottom() + 30.0), Align2::LEFT_CENTER, sub, FontId::monospace(10.0), theme::text_2());
            if r.clicked() {
                action = EmptyAction::Recent(e.path.clone());
            }
        }
    }

    // The shortcut hint only where it doesn't run into the card or shelf.
    if content_bottom + 8.0 <= full.bottom() - HINT_H {
        p.text(
            pos2(full.center().x, full.bottom() - 18.0),
            Align2::CENTER_CENTER,
            tr("Space play/pause · ←/→ seek · ↑/↓ volume · F full screen"),
            FontId::proportional(11.0),
            theme::text_3(),
        );
    }

    action
}

fn draw_error(p: &egui::Painter, full: Rect, err: &str) {
    let c = full.center();
    p.text(c - vec2(0.0, 14.0), Align2::CENTER_CENTER, tr("Couldn't load the playback engine"), FontId::proportional(15.0), theme::text());
    p.text(c + vec2(0.0, 12.0), Align2::CENTER_CENTER, err, FontId::monospace(11.0), theme::text_2());
}

pub fn fmt_time(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t % 3600 / 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

fn fmt_speed(s: f64) -> String {
    if (s * 10.0).fract().abs() < 1e-6 { format!("{s:.1}×") } else { format!("{s:.2}×") }
}

// ---- Playlist sidebar ------------------------------------------------------

const ROW_H: f32 = 36.0;

fn edge_handle_rect(stage: Rect) -> Rect {
    Rect::from_min_size(
        pos2(stage.right() - SIDEBAR_HANDLE_W, stage.center().y - 30.0),
        vec2(SIDEBAR_HANDLE_W, 60.0),
    )
}

/// A small tab on the right edge of the video, vertically centered.
/// Shows "‹" (open playlist) or "›" (close it). Returns true when clicked.
fn draw_edge_handle(ui: &mut egui::Ui, stage: Rect, open: bool, alpha: f32) -> bool {
    let rect = edge_handle_rect(stage);
    let resp = ui.interact(rect, ui.scope_id().with("edge_handle_btn"), Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    let radius = egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 };
    p.rect_filled(rect, radius, theme::scrim(((if hovered { 220.0 } else { 160.0 }) * alpha) as u8));
    p.rect_stroke(rect, radius, Stroke::new(0.5, theme::accent_alpha((60.0 * alpha) as u8)), StrokeKind::Inside);
    let c = rect.center();
    let dir = if open { 1.0 } else { -1.0 };
    let color = (if hovered { ACCENT } else { TEXT }).gamma_multiply(alpha);
    let stroke = Stroke::new(1.8, color);
    p.line_segment([pos2(c.x - dir * 3.5, c.y - 7.0), pos2(c.x + dir * 3.5, c.y)], stroke);
    p.line_segment([pos2(c.x + dir * 3.5, c.y), pos2(c.x - dir * 3.5, c.y + 7.0)], stroke);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

enum SideAction {
    Play(usize),
    Remove(usize),
    Move(usize, usize),
    ToggleShuffle,
    CycleLoop,
}

impl App {
    fn draw_sidebar(&mut self, ui: &mut egui::Ui, side: Rect, t: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter_at(side);
        self.side_rect = side;
        p.rect_filled(side, 0.0, theme::glass(226));
        p.line_segment([side.left_top(), side.left_bottom()], Stroke::new(0.5, Color32::from_white_alpha(38)));
        let a = t.clamp(0.0, 1.0);
        let left = side.left();
        let right = left + SIDEBAR_W;
        let mut action: Option<SideAction> = None;

        // Native macOS segmented control header
        let hy = side.top() + 26.0;
        let n = self.playlist.len();
        let seg = Rect::from_min_size(pos2(left + 12.0, hy - 13.0), vec2(188.0, 26.0));
        p.rect_filled(seg, 9.0, Color32::from_black_alpha(78));
        p.rect_stroke(seg, 9.0, Stroke::new(0.5, Color32::from_white_alpha(24)), StrokeKind::Inside);
        let tabs = [(false, format!("{} · {n}", tr("Playlist"))), (true, format!("{} · {}", tr("Marks"), self.marks.len()))];
        for (idx, (marks, label)) in tabs.into_iter().enumerate() {
            let on = self.side_marks == marks;
            let r = Rect::from_min_size(seg.min + vec2(2.0 + idx as f32 * 92.0, 2.0), vec2(92.0, 22.0));
            let resp = ui.interact(r, ui.scope_id().with(("side_tab", marks)), Sense::click());
            if on {
                p.rect_filled(r, 7.0, Color32::from_white_alpha((52.0 * a) as u8));
            }
            p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if on { Color32::WHITE } else if resp.hovered() { TEXT } else { TEXT_2 });
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                self.side_marks = marks;
                self.side_scroll = 0.0;
            }
        }
        if self.side_marks {
            self.draw_marks(ui, side, a);
            return;
        }
        let loop_mode = self.playlist.loop_mode;
        let header_btn = |ui: &mut egui::Ui, cx: f32, id: &str, icon: Icon, on: bool| -> bool {
            let r = Rect::from_center_size(pos2(cx, hy), vec2(28.0, 28.0));
            let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
            let c = if on { ACCENT } else if resp.hovered() { TEXT } else { TEXT_3.lerp_to_gamma(TEXT_2, 0.5) };
            if resp.hovered() {
                p.circle_filled(r.center(), 14.0, theme::accent_alpha(16));
            }
            icons::draw(&p, icon, r.center(), 14.0, c.gamma_multiply(a));
            resp.clicked()
        };
        let loop_icon = if loop_mode == LoopMode::One { Icon::RepeatOne } else { Icon::Repeat };
        if header_btn(ui, right - 24.0, "pl_loop", loop_icon, loop_mode != LoopMode::Off) {
            action = Some(SideAction::CycleLoop);
        }
        if header_btn(ui, right - 54.0, "pl_shuffle", Icon::Shuffle, self.playlist.shuffle()) {
            action = Some(SideAction::ToggleShuffle);
        }

        // List
        let list = Rect::from_min_max(pos2(left, side.top() + 48.0), pos2(right, side.bottom() - 34.0));
        let max_scroll = (n as f32 * ROW_H - list.height()).max(0.0);
        if self.scroll_to_current {
            if let Some(c) = self.playlist.current {
                let top = c as f32 * ROW_H;
                if top < self.side_scroll {
                    self.side_scroll = top;
                } else if top + ROW_H > self.side_scroll + list.height() {
                    self.side_scroll = top + ROW_H - list.height();
                }
            }
            self.scroll_to_current = false;
        }
        self.side_scroll = self.side_scroll.clamp(0.0, max_scroll);
        let lp = ui.painter_at(list.intersect(side));

        if n == 0 {
            lp.text(list.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, tr("Playlist is empty"), FontId::proportional(13.0), TEXT_2.gamma_multiply(a));
            lp.text(list.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, tr("Drop files or folders to play"), FontId::proportional(11.0), TEXT_3.gamma_multiply(a));
        }

        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let dragging = self.drag_from.is_some();
        let drop_index = pointer.map(|p| {
            (((p.y - list.top() + self.side_scroll) / ROW_H) + 0.5).floor().clamp(0.0, n as f32) as usize
        });

        // Index column grows with the number of digits (e.g. 20001 items).
        let idx_w = (n.max(10).to_string().len() as f32 * 7.5 + 14.0).max(30.0);
        for i in 0..n {
            let y = list.top() + i as f32 * ROW_H - self.side_scroll;
            if y + ROW_H < list.top() || y > list.bottom() {
                continue;
            }
            let row = Rect::from_min_size(pos2(left, y), vec2(SIDEBAR_W, ROW_H));
            let resp = ui.interact(row.intersect(list), ui.scope_id().with(("pl_row", i)), Sense::click_and_drag());
            let current = self.playlist.current == Some(i);
            let being_dragged = self.drag_from == Some(i);

            if current {
                lp.rect_filled(row, 0.0, theme::accent_alpha(14));
                lp.line_segment([row.left_top(), row.left_bottom()], Stroke::new(2.0, ACCENT.gamma_multiply(a)));
            } else if resp.hovered() && !dragging {
                lp.rect_filled(row, 0.0, Color32::from_white_alpha(6));
            }
            let fade = if being_dragged { 0.4 } else { a };
            let cy = row.center().y;
            lp.text(
                pos2(left + 16.0, cy),
                Align2::LEFT_CENTER,
                format!("{:02}", i + 1),
                FontId::monospace(11.0),
                (if current { ACCENT } else { TEXT_3 }).gamma_multiply(fade),
            );
            let close_rect = Rect::from_center_size(pos2(right - 20.0, cy), vec2(24.0, 24.0));
            let row_hot = !dragging && (resp.hovered() || ui.rect_contains_pointer(close_rect));
            let title_w = SIDEBAR_W - 16.0 - idx_w - if row_hot { 34.0 } else { 14.0 };
            let title = elide(&lp, &self.playlist.items[i].title, FontId::proportional(12.0), title_w);
            lp.text(
                pos2(left + 16.0 + idx_w, cy),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(12.0),
                (if current { TEXT } else { TEXT_2 }).gamma_multiply(fade),
            );

            if row_hot {
                let cresp = ui.interact(close_rect, ui.scope_id().with(("pl_rm", i)), Sense::click());
                icons::draw(&lp, Icon::Close, close_rect.center(), 12.0, if cresp.hovered() { ACCENT } else { TEXT_3 });
                if cresp.clicked() {
                    action = Some(SideAction::Remove(i));
                }
            }

            if resp.drag_started() {
                self.drag_from = Some(i);
            } else if resp.clicked() && action.is_none() {
                action = Some(SideAction::Play(i));
            }
            if resp.hovered() || resp.dragged() {
                ctx.set_cursor_icon(if dragging { CursorIcon::Grabbing } else { CursorIcon::PointingHand });
            }
        }

        // Drop indicator and finishing a drag.
        let released = ctx.input(|i| !i.pointer.primary_down());
        if let (Some(from), Some(to)) = (self.drag_from, drop_index) {
            let y = list.top() + to as f32 * ROW_H - self.side_scroll;
            lp.line_segment([pos2(left + 8.0, y), pos2(right - 8.0, y)], Stroke::new(2.0, ACCENT));
            if released {
                let target = if to > from { to - 1 } else { to };
                action = Some(SideAction::Move(from, target));
                self.drag_from = None;
            }
        } else if self.drag_from.is_some() && released {
            self.drag_from = None;
        }

        p.text(
            pos2(left + 16.0, side.bottom() - 17.0),
            Align2::LEFT_CENTER,
            tr("Drag to reorder · L to hide"),
            FontId::proportional(10.0),
            TEXT_3.gamma_multiply(a),
        );

        match action {
            Some(SideAction::Play(i)) => self.play_index(i),
            Some(SideAction::Move(from, to)) => self.playlist.move_item(from, to),
            Some(SideAction::Remove(i)) => {
                if self.playlist.remove(i) {
                    match self.playlist.current {
                        Some(c) => self.play_index(c),
                        None => {
                            if let Some(pl) = &self.player {
                                pl.stop();
                            }
                        }
                    }
                }
            }
            Some(SideAction::ToggleShuffle) => {
                self.tracker.settings.shuffle = !self.tracker.settings.shuffle;
                self.tracker.save_settings();
                self.sync_playlist_settings();
                let on = self.tracker.settings.shuffle;
                self.show_osd(&ctx, if on { "SHUFFLE  ON" } else { "SHUFFLE  OFF" });
            }
            Some(SideAction::CycleLoop) => {
                let next = self.tracker.settings.loop_mode.cycle();
                self.tracker.settings.loop_mode = next;
                self.tracker.save_settings();
                self.sync_playlist_settings();
                let label = match next {
                    LoopMode::Off => "LOOP  OFF",
                    LoopMode::All => "LOOP  ALL",
                    LoopMode::One => "LOOP  ONE",
                };
                self.show_osd(&ctx, label);
            }
            None => {}
        }
    }
}

impl App {
    /// The sidebar's other tab: chapters and bookmarks in time order.
    fn draw_marks(&mut self, ui: &mut egui::Ui, side: Rect, a: f32) {
        let ctx = ui.ctx().clone();
        let left = side.left();
        let right = left + SIDEBAR_W;
        let p = ui.painter_at(side);
        let list = Rect::from_min_max(pos2(left, side.top() + 48.0), pos2(right, side.bottom() - 34.0));
        let lp = ui.painter_at(list.intersect(side));
        let rows = self.marks.rows();
        self.side_scroll = self.side_scroll.clamp(0.0, (rows.len() as f32 * ROW_H - list.height()).max(0.0));
        if rows.is_empty() {
            lp.text(list.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, tr("No chapters or bookmarks"), FontId::proportional(13.0), TEXT_2.gamma_multiply(a));
        }
        let pos = self.player.as_ref().map_or(0.0, |pl| pl.state.position);
        let current = marks::current_row(&rows, pos);
        let mut seek: Option<f64> = None;
        let mut remove: Option<i64> = None;
        for (i, row) in rows.iter().enumerate() {
            let y = list.top() + i as f32 * ROW_H - self.side_scroll;
            if y + ROW_H < list.top() || y > list.bottom() {
                continue;
            }
            let r = Rect::from_min_size(pos2(left, y), vec2(SIDEBAR_W, ROW_H));
            let resp = ui.interact(r.intersect(list), ui.scope_id().with(("mark_row", i)), Sense::click());
            let on = current == Some(i);
            if on {
                lp.rect_filled(r, 0.0, theme::accent_alpha(14));
                lp.line_segment([r.left_top(), r.left_bottom()], Stroke::new(2.0, ACCENT.gamma_multiply(a)));
            } else if resp.hovered() {
                lp.rect_filled(r, 0.0, Color32::from_white_alpha(6));
            }
            let cy = r.center().y;
            lp.text(pos2(left + 16.0, cy), Align2::LEFT_CENTER, fmt_time(row.time), FontId::monospace(11.0), (if on { ACCENT } else { TEXT_3 }).gamma_multiply(a));
            let title_x = left + 76.0;
            let mut title_w = right - title_x - 14.0;
            if row.bookmark.is_some() {
                icons::draw(&lp, Icon::StarFilled, pos2(title_x + 6.0, cy), 12.0, BOOKMARK_COLOR.gamma_multiply(a));
                title_w -= 18.0;
            }
            let close = Rect::from_center_size(pos2(right - 20.0, cy), vec2(24.0, 24.0));
            let hot = row.bookmark.is_some() && (resp.hovered() || ui.rect_contains_pointer(close));
            if hot {
                title_w -= 20.0;
            }
            let x = if row.bookmark.is_some() { title_x + 18.0 } else { title_x };
            let title = elide(&lp, &row.title, FontId::proportional(12.0), title_w);
            lp.text(pos2(x, cy), Align2::LEFT_CENTER, title, FontId::proportional(12.0), (if on { TEXT } else { TEXT_2 }).gamma_multiply(a));
            if hot {
                let cresp = ui.interact(close, ui.scope_id().with(("mark_rm", i)), Sense::click());
                icons::draw(&lp, Icon::Close, close.center(), 12.0, if cresp.hovered() { ACCENT } else { TEXT_3 });
                if cresp.clicked() {
                    remove = row.bookmark;
                }
            }
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() && remove.is_none() {
                seek = Some(row.time);
            }
        }
        let hint = tf("{}B to bookmark · G to hide", &[&theme::CMD]);
        p.text(pos2(left + 16.0, side.bottom() - 17.0), Align2::LEFT_CENTER, hint, FontId::proportional(10.0), TEXT_3.gamma_multiply(a));

        if let (Some(t), Some(pl)) = (seek, &self.player) {
            pl.seek_to(t, true);
        }
        if let (Some(id), Some(store), Some(key)) = (remove, &self.tracker.store, &self.marks.key) {
            store.remove_bookmark(id);
            self.marks.bookmarks = store.bookmarks(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
