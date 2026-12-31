//! The settings overlay (Playback / Sound / Picture / Subtitles / History / Shortcuts), drawn in the tech-minimal style.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::audio_output::DeviceRow;
use crate::history::{ResumeMode, Settings, Store};
use crate::icons::{self, Icon};
use crate::i18n::{tf, tr};
use crate::playlist::LoopMode;
use crate::theme::{self, ACCENT};

#[derive(Default)]
pub struct PanelState {
    /// Time until which "Clear play stats" is armed for a confirming second click.
    confirm_stats_until: f64,
    page: Page,
    stats: crate::stats_page::StatsState,
    bin: crate::recycle_page::BinState,
}

impl PanelState {
    pub fn finish_bin(&mut self) { self.bin.finish_batch(); }

    pub fn poll_bin(&mut self, ctx: &egui::Context) -> bool {
        self.bin.poll_batch(ctx)
    }

    /// Closes a dialog open on the current page; false when there's none.
    pub fn cancel_dialog(&mut self) -> bool {
        self.page == Page::RecycleBin && self.bin.cancel_dialog()
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Page {
    #[default]
    Playback,
    Audio,
    Video,
    Subtitles,
    Interface,
    Library,
    RecycleBin,
    History,
    Stats,
    Shortcuts,
}

#[derive(Default)]
pub struct Actions {
    pub settings_changed: bool,
    pub clear_history: bool,
    pub clear_stats: bool,
    pub close: bool,
    pub check_update: bool,
    pub device_volume: Option<(String, f64)>,
    pub forget_device: Option<String>,
    pub toggle_lock: bool,
    pub clear_library: bool,
    /// Ask for the library's password.
    pub unlock_library: bool,
}

const W: f32 = 660.0;
const NAV_W: f32 = 132.0;
const ROW_H: f32 = 58.0;
const DEVICE_ROW_H: f32 = 44.0;
const VOLUME_STEP: f64 = 5.0;

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    full: Rect,
    st: &mut PanelState,
    settings: &mut Settings,
    incognito: &mut bool,
    stats: (i64, i64),
    store: Option<&Store>,
    update_status: &str,
    devices: &[DeviceRow],
    has_password: bool,
    library_locked: bool,
    library: Option<&crate::library::Library>,
) -> Actions {
    let mut out = Actions::default();
    let p = ui.painter().clone();
    let now = ui.ctx().input(|i| i.time);

    // Backdrop: click outside closes.
    p.rect_filled(full, 0.0, theme::scrim(170));
    let height = 56.0 + ROW_H * 7.0 + 64.0;
    let panel = Rect::from_center_size(full.center(), vec2(W.min(full.width() - 32.0), height.min(full.height() - 32.0)));
    let backdrop = ui.interact(full, ui.scope_id().with("settings_backdrop"), Sense::click());
    // Swallow clicks on the panel so they don't reach the backdrop.
    let _panel_blocker = ui.interact(panel, ui.scope_id().with("settings_panel"), Sense::click());
    if backdrop.clicked() {
        out.close = true;
    }

    p.rect_filled(panel, 18.0, theme::bg());
    p.rect_stroke(panel, 18.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);

    // ---- macOS System Settings Sidebar ----
    let nav = Rect::from_min_size(panel.min, vec2(NAV_W, panel.height()));
    let page_title = draw_nav(ui, &p, nav, st);

    // Page title at top-left of right pane (macOS System Settings header)
    p.text(pos2(nav.right() + 24.0, panel.top() + 24.0), Align2::LEFT_CENTER, page_title, FontId::proportional(16.0), theme::text());

    if close_button(ui, &p, panel) {
        out.close = true;
    }

    // ---- Rows ----
    if st.page == Page::Stats {
        crate::stats_page::show(ui, &p, panel, nav.right(), &mut st.stats, store, now);
        return out;
    }
    if st.page == Page::RecycleBin && library_locked {
        // Its names and pictures are the library's.
        let middle = pos2((nav.right() + panel.right()) / 2.0, panel.center().y);
        p.text(middle - vec2(0.0, 24.0), Align2::CENTER_CENTER, tr("The recycle bin is locked with the library"), FontId::proportional(13.5), theme::text_2());
        let place = Rect::from_center_size(middle + vec2(0.0, 14.0), vec2(160.0, 30.0));
        out.unlock_library = ui.put(place, egui::Button::new(tr("Enter password…"))).clicked();
        return out;
    }
    if st.page == Page::RecycleBin {
        let bin = crate::recycle_page::show(ui, &p, panel, nav.right(), &mut st.bin, library, settings, now);
        out.settings_changed |= bin.settings_changed;
        return out;
    }
    if st.page == Page::Audio {
        audio_page(ui, &p, panel, nav.right(), settings, devices, &mut out);
        return out;
    }

    let body = Rect::from_min_max(pos2(nav.right(), panel.top() + 44.0), pos2(panel.right(), panel.bottom() - 8.0));
    let content_h = match st.page {
        Page::Playback => ROW_H * 3.0 + 16.0,
        Page::Audio | Page::Stats | Page::RecycleBin => 0.0,
        Page::Video | Page::Library => ROW_H * 2.0 + 16.0,
        Page::Subtitles => ROW_H * 4.0 + 16.0,
        Page::Interface => ROW_H * 7.0 + 16.0,
        Page::Shortcuts => 17.0 * 30.0 + 24.0,
        Page::History => ROW_H * 7.0 + 52.0,
    };
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("settings_scroll", st.page as u8))
            .auto_shrink(false)
            .show(ui, |ui| {
                let (canvas, _) = ui.allocate_exact_size(vec2(body.width(), content_h), Sense::hover());
                let p = ui.painter().clone();
                let card_left = canvas.left() + 20.0;
                let card_right = canvas.right() - 20.0;
                // Apple Inset Grouped Card backdrop for row-based pages.
                let group_rows = match st.page {
                    Page::Playback => 3,
                    Page::Video | Page::Library => 2,
                    Page::Subtitles => 4,
                    Page::Interface | Page::History => 7,
                    _ => 0,
                };
                if group_rows > 0 {
                    let card = Rect::from_min_max(pos2(card_left, canvas.top()), pos2(card_right, canvas.top() + ROW_H * group_rows as f32));
                    p.rect_filled(card, 12.0, theme::panel());
                    p.rect_stroke(card, 12.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
                }
                let left = card_left + 16.0;
                let right = card_right - 16.0;
                let mut rows = Rows { p: p.clone(), left, right, y: canvas.top() };
                match st.page {
                    Page::Playback => playback_page(ui, &mut rows, settings, &mut out),
                    Page::Video => video_page(ui, &mut rows, settings, &mut out),
                    Page::Subtitles => subtitles_page(ui, &mut rows, settings, &mut out),
                    Page::Interface => interface_page(ui, &mut rows, settings, update_status, &mut out),
                    Page::Library => library_page(ui, &mut rows, has_password, &mut out),
                    Page::Shortcuts => shortcuts_page(&rows),
                    Page::History => history_page(ui, &mut rows, st, settings, incognito, stats, now, &mut out),
                    Page::Audio | Page::Stats | Page::RecycleBin => {}
                }
            });
    });
    out
}

/// Rows down a settings page, one `ROW_H` apart.
struct Rows {
    p: egui::Painter,
    left: f32,
    right: f32,
    y: f32,
}

impl Rows {
    /// The next row's rect.
    fn next(&mut self) -> Rect {
        let r = Rect::from_min_max(pos2(self.left, self.y), pos2(self.right, self.y + ROW_H));
        self.y += ROW_H;
        r
    }
}

/// The page list on the left. Returns the open page's title.
fn draw_nav(ui: &mut egui::Ui, p: &egui::Painter, nav: Rect, st: &mut PanelState) -> &'static str {
p.rect_filled(nav, egui::CornerRadius { nw: 18, sw: 18, ne: 0, se: 0 }, theme::panel());
p.line_segment([nav.right_top(), nav.right_bottom()], Stroke::new(0.5, theme::line()));
p.text(nav.min + vec2(16.0, 24.0), Align2::LEFT_CENTER, "Settings", FontId::proportional(12.0), theme::text_3());
let pages = [
    (Page::Playback, tr("Play"), Color32::from_rgb(0x0A, 0x84, 0xFF), Icon::Play),
    (Page::Audio, tr("Audio"), Color32::from_rgb(0xFF, 0x37, 0x5F), Icon::Volume),
    (Page::Video, tr("Video"), Color32::from_rgb(0x5E, 0x5C, 0xE6), Icon::Fullscreen),
    (Page::Subtitles, tr("Subtitles"), Color32::from_rgb(0xFF, 0x9F, 0x0A), Icon::List),
    (Page::Interface, tr("Interface"), Color32::from_rgb(0x64, 0xD2, 0xFF), Icon::Settings),
    (Page::Library, tr("Library"), Color32::from_rgb(0xBF, 0x5A, 0xF2), Icon::Folder),
    (Page::RecycleBin, tr("Recycle bin"), Color32::from_rgb(0x8E, 0x8E, 0x93), Icon::Trash),
    (Page::History, tr("History"), Color32::from_rgb(0x30, 0xD1, 0x58), Icon::Repeat),
    (Page::Stats, tr("Statistics"), Color32::from_rgb(0xFF, 0x64, 0x82), Icon::Chart),
    (Page::Shortcuts, tr("Shortcuts"), Color32::from_rgb(0x8E, 0x8E, 0x93), Icon::StarFilled),
];
let mut page_title = tr("Play");
for (i, (page, name, dot, icon)) in pages.into_iter().enumerate() {
    let item = Rect::from_min_size(nav.min + vec2(8.0, 44.0 + 34.0 * i as f32), vec2(NAV_W - 16.0, 30.0));
    let resp = ui.interact(item, ui.scope_id().with(("settings_nav", i)), Sense::click());
    let on = st.page == page;
    if on {
        page_title = name;
        p.rect_filled(item, 9.0, ACCENT);
    } else if resp.hovered() {
        p.rect_filled(item, 9.0, theme::tint(14));
    }
    let badge = Rect::from_center_size(pos2(item.left() + 15.0, item.center().y), vec2(18.0, 18.0));
    p.rect_filled(badge, 5.0, if on { Color32::from_white_alpha(64) } else { dot });
    icons::draw(p, icon, badge.center(), 10.0, Color32::WHITE);
    let c = if on { Color32::WHITE } else if resp.hovered() { theme::text() } else { theme::text_2() };
    p.text(item.left_center() + vec2(32.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), c);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        st.page = page;
    }
}
    page_title
}

/// The close button in the top-right corner. Returns true when clicked.
fn close_button(ui: &mut egui::Ui, p: &egui::Painter, panel: Rect) -> bool {
let close = Rect::from_center_size(pos2(panel.right() - 22.0, panel.top() + 22.0), vec2(26.0, 26.0));
let cresp = ui.interact(close, ui.scope_id().with("settings_close"), Sense::click());
if cresp.hovered() {
    p.circle_filled(close.center(), 13.0, theme::tint(18));
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
}
let cc = if cresp.hovered() { ACCENT } else { theme::text_2() };
let d = 5.0;
p.line_segment([close.center() + vec2(-d, -d), close.center() + vec2(d, d)], Stroke::new(1.4, cc));
p.line_segment([close.center() + vec2(-d, d), close.center() + vec2(d, -d)], Stroke::new(1.4, cc));
    cresp.clicked()
}

/// Volume per output device.
fn audio_page(ui: &mut egui::Ui, p: &egui::Painter, panel: Rect, nav_right: f32, settings: &mut Settings, devices: &[DeviceRow], out: &mut Actions) {
    let left = nav_right + 24.0;
    let right = panel.right() - 24.0;
    let y = panel.top() + 44.0;
    let r = Rect::from_min_max(pos2(left, y), pos2(right, y + ROW_H));
    draw_row_label(p, r, tr("Volume per device"), tr("Headphones, speakers and other outputs each keep their own volume"), true);
    if toggle(ui, p, r, "device_volume", settings.device_volume, true) {
        settings.device_volume = !settings.device_volume;
        out.settings_changed = true;
    }
    let area = Rect::from_min_max(pos2(left, y + ROW_H + 8.0), pos2(right, panel.bottom() - 16.0));
    device_list(ui, area, devices, settings.device_volume, out);
}

/// Queue, loop and shuffle.
fn playback_page(ui: &mut egui::Ui, rows: &mut Rows, settings: &mut Settings, out: &mut Actions) {
    let p = rows.p.clone();
    let label = |r: Rect, title: &str, desc: &str, enabled: bool| draw_row_label(&p, r, title, desc, enabled);
    let r = rows.next();
    label(r, tr("Queue the folder"), tr("Opening one file also queues the rest of its folder, in name order"), true);
    if toggle(ui, &p, r, "fill_folder", settings.fill_folder, true) {
        settings.fill_folder = !settings.fill_folder;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("After playback"), "", true);
    let modes = [LoopMode::Off, LoopMode::All, LoopMode::One];
    let sel = modes.iter().position(|m| *m == settings.loop_mode).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "loop_mode", &[tr("Next"), tr("Loop list"), tr("Loop one")], sel, true) {
        settings.loop_mode = modes[i];
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Shuffle"), tr("Every file plays once before any repeats"), true);
    if toggle(ui, &p, r, "shuffle", settings.shuffle, true) {
        settings.shuffle = !settings.shuffle;
        out.settings_changed = true;
    }
}

/// Decoding and aspect ratio.
fn video_page(ui: &mut egui::Ui, rows: &mut Rows, settings: &mut Settings, out: &mut Actions) {
    let p = rows.p.clone();
    let label = |r: Rect, title: &str, desc: &str, enabled: bool| draw_row_label(&p, r, title, desc, enabled);
    let r = rows.next();
    label(r, tr("Hardware decoding"), tr("Uses the GPU to save power and CPU. Turn off if the picture looks wrong"), true);
    if toggle(ui, &p, r, "hwdec", settings.hwdec, true) {
        settings.hwdec = !settings.hwdec;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Aspect ratio"), "", true);
    let opts = ["auto", "16:9", "4:3", "2.35:1", "21:9", "stretch"];
    let sel = opts.iter().position(|o| *o == settings.aspect).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "aspect", &[tr("Original"), "16:9", "4:3", "2.35:1", "21:9", tr("Stretch")], sel, true) {
        settings.aspect = opts[i].to_string();
        out.settings_changed = true;
    }
}

/// Subtitle loading, size, position and language.
fn subtitles_page(ui: &mut egui::Ui, rows: &mut Rows, settings: &mut Settings, out: &mut Actions) {
    let p = rows.p.clone();
    let label = |r: Rect, title: &str, desc: &str, enabled: bool| draw_row_label(&p, r, title, desc, enabled);
    let r = rows.next();
    label(r, tr("Auto-load subtitles"), tr("Loads .srt, .ass and similar files named after the video"), true);
    if toggle(ui, &p, r, "sub_auto", settings.sub_auto, true) {
        settings.sub_auto = !settings.sub_auto;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Size|subtitle"), "", true);
    let sizes = [36u32, 46, 58, 72];
    let sel = sizes.iter().position(|v| *v == settings.sub_size).unwrap_or(1);
    if let Some(i) = segment(ui, &p, r, "sub_size", &[tr("Small"), tr("Medium"), tr("Large"), tr("Huge")], sel, true) {
        settings.sub_size = sizes[i];
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Position"), "", true);
    let poss = [100u32, 95, 88];
    let sel = poss.iter().position(|v| *v == settings.sub_pos).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "sub_pos", &[tr("Bottom"), tr("Higher"), tr("Highest")], sel, true) {
        settings.sub_pos = poss[i];
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Preferred language"), tr("Picked first when a file has several tracks"), true);
    let langs = ["auto", "zh", "en"];
    let sel = langs.iter().position(|v| *v == settings.sub_lang).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "sub_lang", &[tr("Auto"), tr("Chinese"), tr("English")], sel, true) {
        settings.sub_lang = langs[i].to_string();
        out.settings_changed = true;
    }
}

/// Theme, language, windows and updates.
fn interface_page(ui: &mut egui::Ui, rows: &mut Rows, settings: &mut Settings, update_status: &str, out: &mut Actions) {
    let p = rows.p.clone();
    let label = |r: Rect, title: &str, desc: &str, enabled: bool| draw_row_label(&p, r, title, desc, enabled);
    let r = rows.next();
    label(r, tr("Theme"), tr("Library and settings only. Playback controls stay dark"), true);
    let themes = ["dark", "light", "system"];
    let sel = themes.iter().position(|v| *v == settings.theme).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "theme", &[tr("Dark"), tr("Light"), tr("System")], sel, true) {
        settings.theme = themes[i].to_string();
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, crate::i18n::LANGUAGE_LABEL, "", true);
    let names = crate::i18n::LANGUAGE_NAMES;
    let sel = names.iter().position(|(code, _)| *code == settings.language).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "language", &[names[0].1, names[1].1], sel, true) {
        settings.language = names[i].0.to_string();
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Several windows"), tr("Opening a video starts another window, each playing on its own (Ctrl/⌘+N for an empty one)"), true);
    if toggle(ui, &p, r, "multi_window", settings.multi_window, true) {
        settings.multi_window = !settings.multi_window;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Remember window layout"), tr("Reopens the window at its last size and place. Off: a small window in the middle"), true);
    if toggle(ui, &p, r, "remember_window", settings.remember_window, true) {
        settings.remember_window = !settings.remember_window;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Check for updates"), tr("Asks GitHub at most once a day. Sends no usage data"), true);
    if toggle(ui, &p, r, "auto_update", settings.auto_update, true) {
        settings.auto_update = !settings.auto_update;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Download updates"), tr("Downloads in the background, then installs on restart or exit"), settings.auto_update);
    if toggle(ui, &p, r, "auto_download", settings.auto_download, settings.auto_update) {
        settings.auto_download = !settings.auto_download;
        out.settings_changed = true;
    }

    let r = rows.next();
    label(r, &tf("Version {}", &[&crate::update::CURRENT_VERSION]), update_status, true);
    if text_link(ui, &p, r.right_center(), "check_update", tr("Check now"), ACCENT).clicked {
        out.check_update = true;
    }
}

/// The library password, and clearing the library.
fn library_page(ui: &mut egui::Ui, rows: &mut Rows, locked: bool, out: &mut Actions) {
    let p = rows.p.clone();
    let label = |r: Rect, title: &str, desc: &str, enabled: bool| draw_row_label(&p, r, title, desc, enabled);
    let right = rows.right;
    let r = rows.next();
    label(r, tr("Library password"), tr("Asks for a password before opening the library"), true);
    if toggle(ui, &p, r, "library_lock", locked, true) {
        out.toggle_lock = true;
    }
    let r = rows.next();
    label(r, tr("Clear library"), tr("Removes all folders, tags, and sets. Video files stay."), true);
    if text_link(ui, &p, pos2(right, r.center().y), "clear_library", tr("Clear"), Color32::from_rgb(0xF8, 0x51, 0x49)).clicked {
        out.clear_library = true;
    }
}

/// Keyboard shortcuts in two columns.
fn shortcuts_page(rows: &Rows) {
    let p = &rows.p;
    let (left, right, y) = (rows.left, rows.right, rows.y);
    let cmd = crate::theme::CMD;
    let keys: Vec<(String, &str)> = vec![
        ("Space / K".into(), tr("Play / pause")),
        ("← / →".into(), tr("Seek 5 s")),
        (format!("{cmd}← / →"), tr("Seek 60 s")),
        (tr("↑ / ↓ / wheel").into(), tr("Volume ±5%")),
        ("M".into(), tr("Mute")),
        ("F / Enter".into(), tr("Full screen")),
        ("Esc".into(), tr("Exit full screen")),
        ("Home".into(), tr("Back to start")),
        ("[ / ]".into(), tr("Slower / faster")),
        ("Backspace".into(), tr("Reset to 1.0×")),
        ("C".into(), tr("Next subtitle")),
        ("N / P".into(), tr("Next / previous")),
        ("L".into(), tr("Playlist")),
        ("G".into(), tr("Chapters, bookmarks")),
        ("= / - / 0".into(), tr("Zoom in / out / reset")),
        ("Shift+← / →".into(), tr("Previous / next chapter")),
        ("J / Shift+J".into(), tr("Next / previous rewatched part")),
        (format!("{cmd}B"), tr("Add bookmark")),
        (", / .".into(), tr("Previous / next frame")),
        ("B".into(), tr("A-B loop")),
        ("V".into(), tr("VR panorama")),
        (format!("{cmd}Shift + P"), tr("Private mode")),
        ("T".into(), tr("Always on top")),
        ("I".into(), tr("Picture-in-picture")),
        ("H".into(), tr("Frameless playback")),
        ("Z".into(), tr("Enlarge a slot (multi-view)")),
        (format!("{cmd}O"), tr("Open file")),
        (format!("{cmd}N"), tr("New window")),
        (format!("{cmd}D"), tr("Toggle favorite")),
        (format!("{cmd}E"), tr("Show in folder")),
        (format!("{cmd}S"), tr("Screenshot to desktop")),
        (format!("{cmd}K"), tr("Search library")),
        (format!("{cmd},"), tr("Settings")),
    ];
    let col_w = (right - left) / 2.0;
    let per_col = keys.len().div_ceil(2);
    for (i, (k, what)) in keys.iter().enumerate() {
        let col = (i / per_col) as f32;
        let rowi = (i % per_col) as f32;
        let x = left + col * col_w;
        let yy = y + 14.0 + rowi * 30.0;
        let g = p.layout_no_wrap(k.clone(), FontId::monospace(10.5), ACCENT);
        let kr = Rect::from_min_size(pos2(x, yy - g.size().y / 2.0 - 3.0), g.size() + vec2(12.0, 6.0));
        p.rect_filled(kr, 6.0, theme::surface());
        p.rect_stroke(kr, 6.0, Stroke::new(1.0, theme::line()), StrokeKind::Inside);
        p.galley(kr.min + vec2(6.0, 3.0), g, ACCENT);
        p.text(pos2(x + 122.0, yy), Align2::LEFT_CENTER, *what, FontId::proportional(12.0), theme::text_2());
    }
}

/// Saved positions, private mode, and clearing history or play stats.
#[allow(clippy::too_many_arguments)]
fn history_page(
    ui: &mut egui::Ui,
    rows: &mut Rows,
    st: &mut PanelState,
    settings: &mut Settings,
    incognito: &mut bool,
    stats: (i64, i64),
    now: f64,
    out: &mut Actions,
) {
    let p = rows.p.clone();
    let label = |r: Rect, title: &str, desc: &str, enabled: bool| draw_row_label(&p, r, title, desc, enabled);
    let (left, right) = (rows.left, rows.right);
    let dep = settings.remember;

    let r = rows.next();
    label(r, tr("Remember position"), tr("Continue where you left off in the same file"), true);
    if toggle(ui, &p, r, "remember", settings.remember, true) {
    settings.remember = !settings.remember;
    out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("When resuming"), "", dep);
    let modes = [ResumeMode::Auto, ResumeMode::Ask, ResumeMode::Start];
    let sel = modes.iter().position(|m| *m == settings.resume_mode).unwrap_or(0);
    if let Some(i) = segment(ui, &p, r, "resume_mode", &[tr("Auto"), tr("Ask"), tr("Restart")], sel, dep) {
    settings.resume_mode = modes[i];
    out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Skip short videos"), tr("No position saved for files shorter than this"), dep);
    let mins = [0u32, 180, 600];
    let sel = mins.iter().position(|m| *m == settings.min_duration).unwrap_or(1);
    if let Some(i) = segment(ui, &p, r, "min_dur", &[tr("Off|short"), tr("3 min"), tr("10 min")], sel, dep) {
    settings.min_duration = mins[i];
    out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Clear when finished"), tr("Past 95% counts as watched, and the position is removed"), dep);
    if toggle(ui, &p, r, "clear_finished", settings.clear_finished, dep) {
    settings.clear_finished = !settings.clear_finished;
    out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Clear history on exit"), tr("Clears positions and recents on exit. Play counts stay"), true);
    if toggle(ui, &p, r, "clear_on_exit", settings.clear_on_exit, true) {
    settings.clear_on_exit = !settings.clear_on_exit;
    out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Show rewatched parts"), tr("Parts you've watched 3 times or more rise above the seek bar. J jumps to the next"), true);
    if toggle(ui, &p, r, "show_replays", settings.show_replays, true) {
    settings.show_replays = !settings.show_replays;
    out.settings_changed = true;
    }

    let r = rows.next();
    label(r, tr("Private mode"), tr("Records nothing and hides watch history and titles in system media controls until restart"), true);
    if toggle(ui, &p, r, "incognito", *incognito, true) {
    *incognito = !*incognito;
    }

    // ---- Footer ----
    let fy = rows.y + 30.0;
    p.text(
    pos2(left, fy),
    Align2::LEFT_CENTER,
    tf("{} positions saved · {} plays", &[&stats.0, &stats.1]),
    FontId::monospace(11.0),
    theme::text_2(),
    );
    let armed = now < st.confirm_stats_until;
    let stats_label = if armed { tr("Click again to confirm") } else { tr("Clear play stats") };
    let r2 = text_link(ui, &p, pos2(right, fy), "clear_stats", stats_label, if armed { Color32::from_rgb(0xF8, 0x51, 0x49) } else { theme::text_2() });
    if r2.clicked {
    if armed {
        out.clear_stats = true;
        st.confirm_stats_until = 0.0;
    } else {
        st.confirm_stats_until = now + 3.0;
    }
    }
    if armed {
    ui.ctx().request_repaint_after_secs((st.confirm_stats_until - now) as f32);
    }
    let r1 = text_link(ui, &p, pos2(r2.left - 20.0, fy), "clear_history", tr("Clear positions now"), ACCENT);
    if r1.clicked {
    out.clear_history = true;
    }
}

fn draw_row_label(p: &egui::Painter, r: Rect, title: &str, desc: &str, enabled: bool) {
    let a = if enabled { 1.0 } else { 0.35 };
    let ty = if desc.is_empty() { r.center().y } else { r.top() + 21.0 };
    p.text(pos2(r.left(), ty), Align2::LEFT_CENTER, title, FontId::proportional(13.0), theme::text().gamma_multiply(a));
    if !desc.is_empty() {
        p.text(pos2(r.left(), r.top() + 40.0), Align2::LEFT_CENTER, desc, FontId::proportional(11.0), theme::text_3().lerp_to_gamma(theme::text_2(), 0.4).gamma_multiply(a));
    }
    p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(0.5, theme::line()));
}

/// The remembered devices, each with its volume.
fn device_list(ui: &mut egui::Ui, area: Rect, devices: &[DeviceRow], enabled: bool, out: &mut Actions) {
    if devices.is_empty() {
        let c = theme::text_2();
        ui.painter().text(area.left_top() + vec2(0.0, 14.0), Align2::LEFT_CENTER, tr("No devices yet"), FontId::proportional(12.0), c);
        return;
    }
    let dim = if enabled { 1.0 } else { 0.35 };
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for device in devices {
                let (r, _) = ui.allocate_exact_size(vec2(area.width() - 8.0, DEVICE_ROW_H), Sense::hover());
                let p = ui.painter().clone();
                let cy = r.center().y;
                p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(0.5, theme::line()));

                // Right to left: forget, plus, value, minus.
                let forget = Rect::from_center_size(pos2(r.right() - 12.0, cy), vec2(24.0, 24.0));
                let plus = forget.translate(vec2(-38.0, 0.0));
                let value = pos2(plus.left() - 26.0, cy);
                let minus = plus.translate(vec2(-76.0, 0.0));
                let id = ui.scope_id().with(("device", &device.id));

                let text = format!("{}%", device.volume.round());
                p.text(value, Align2::CENTER_CENTER, text, FontId::monospace(12.0), theme::text().gamma_multiply(dim));
                if step_button(ui, &p, minus, id.with("minus"), false, enabled) {
                    out.device_volume = Some((device.id.clone(), device.volume - VOLUME_STEP));
                }
                if step_button(ui, &p, plus, id.with("plus"), true, enabled) {
                    out.device_volume = Some((device.id.clone(), device.volume + VOLUME_STEP));
                }

                let name_room = minus.left() - r.left() - 12.0;
                let mut job_w = name_room;
                if device.current {
                    let tag = p.layout_no_wrap(tr("In use").to_string(), FontId::proportional(11.0), ACCENT.gamma_multiply(dim));
                    job_w -= tag.size().x + 10.0;
                    p.galley(pos2(r.left() + job_w + 10.0, cy - tag.size().y / 2.0), tag, ACCENT);
                } else if forget_button(ui, &p, forget, id.with("forget")) {
                    out.forget_device = Some(device.id.clone());
                }
                let mut job = egui::text::LayoutJob::simple_singleline(
                    device.name.clone(),
                    FontId::proportional(13.0),
                    theme::text().gamma_multiply(dim),
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(job_w);
                let galley = p.layout_job(job);
                p.galley(pos2(r.left(), cy - galley.size().y / 2.0), galley, theme::text());
            }
        });
    });
}

fn step_button(ui: &mut egui::Ui, p: &egui::Painter, r: Rect, id: egui::Id, plus: bool, enabled: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(r, id, sense);
    let c = match (enabled, resp.hovered()) {
        (false, _) => theme::text_3(),
        (_, true) => ACCENT,
        _ => theme::text_2(),
    };
    p.rect_stroke(r, 4.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
    let (center, d) = (r.center(), 4.5);
    p.line_segment([center - vec2(d, 0.0), center + vec2(d, 0.0)], Stroke::new(1.4, c));
    if plus {
        p.line_segment([center - vec2(0.0, d), center + vec2(0.0, d)], Stroke::new(1.4, c));
    }
    resp.clicked()
}

fn forget_button(ui: &mut egui::Ui, p: &egui::Painter, r: Rect, id: egui::Id) -> bool {
    let resp = ui.interact(r, id, Sense::click());
    let c = if resp.hovered() { ACCENT } else { theme::text_3() };
    let (center, d) = (r.center(), 4.0);
    p.line_segment([center + vec2(-d, -d), center + vec2(d, d)], Stroke::new(1.2, c));
    p.line_segment([center + vec2(-d, d), center + vec2(d, -d)], Stroke::new(1.2, c));
    resp.clicked()
}

pub(crate) struct LinkResp {
    pub(crate) clicked: bool,
    pub(crate) left: f32,
}

/// Right-aligned text button ending at `right_center`.
pub(crate) fn text_link(ui: &mut egui::Ui, p: &egui::Painter, right_center: egui::Pos2, id: &str, text: &str, color: Color32) -> LinkResp {
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), color);
    let rect = Rect::from_min_size(
        pos2(right_center.x - galley.size().x, right_center.y - galley.size().y / 2.0),
        galley.size(),
    );
    let resp = ui.interact(rect.expand(4.0), ui.scope_id().with(id), Sense::click());
    let c = if resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.3) } else { color };
    p.text(rect.min, Align2::LEFT_TOP, text, FontId::proportional(12.0), c);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    LinkResp { clicked: resp.clicked(), left: rect.left() }
}

/// Apple-style toggle switch at the right edge of `row`. Returns true when clicked.
fn toggle(ui: &mut egui::Ui, p: &egui::Painter, row: Rect, id: &str, on: bool, enabled: bool) -> bool {
    let rect = Rect::from_center_size(pos2(row.right() - 19.0, row.center().y), vec2(38.0, 22.0));
    let resp = ui.interact(rect.expand(6.0), ui.scope_id().with(id), Sense::click());
    let t = ui.ctx().animate_bool_with_time(ui.scope_id().with(id).with("anim"), on, 0.12);
    let a = if enabled { 1.0 } else { 0.35 };
    let track = theme::line().lerp_to_gamma(theme::switch_on(), t);
    p.rect_filled(rect, 11.0, track.gamma_multiply(a));
    let knob_x = rect.left() + 11.0 + t * (rect.width() - 22.0);
    p.circle_filled(pos2(knob_x, rect.center().y), 8.5, Color32::WHITE.gamma_multiply(a));
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

/// Native macOS segmented control at the right edge of `row`. Returns the clicked index.
pub(crate) fn segment(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    row: Rect,
    id: &str,
    labels: &[&str],
    selected: usize,
    enabled: bool,
) -> Option<usize> {
    let font = FontId::proportional(12.0);
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| p.layout_no_wrap(l.to_string(), font.clone(), theme::text()).size().x + 18.0)
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 2.0 * (labels.len() as f32 - 1.0) + 6.0;
    let track = Rect::from_min_size(pos2(row.right() - total, row.center().y - 14.0), vec2(total, 28.0));
    let a = if enabled { 1.0 } else { 0.35 };
    p.rect_filled(track, 9.0, theme::surface().gamma_multiply(a));
    p.rect_stroke(track, 9.0, Stroke::new(0.5, theme::line().gamma_multiply(a)), StrokeKind::Inside);

    let mut x = track.left() + 3.0;
    let mut clicked = None;
    for (i, (label, w)) in labels.iter().zip(&widths).enumerate() {
        let rect = Rect::from_min_size(pos2(x, track.top() + 3.0), vec2(*w, 22.0));
        let resp = ui.interact(rect, ui.scope_id().with(id).with(i), Sense::click());
        let on = i == selected;
        if on {
            let active_bg = if theme::is_light() { Color32::WHITE } else { Color32::from_white_alpha(44) };
            p.rect_filled(rect, 7.0, active_bg.gamma_multiply(a));
            p.rect_stroke(rect, 7.0, Stroke::new(0.5, theme::line().gamma_multiply(a)), StrokeKind::Inside);
        } else if enabled && resp.hovered() {
            p.rect_filled(rect, 7.0, theme::tint(14));
        }
        let color = if on || (enabled && resp.hovered()) { theme::text() } else { theme::text_2() };
        p.text(rect.center(), Align2::CENTER_CENTER, *label, font.clone(), color.gamma_multiply(a));
        if enabled && resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if enabled && resp.clicked() && !on {
            clicked = Some(i);
        }
        x += w + 2.0;
    }
    clicked
}
