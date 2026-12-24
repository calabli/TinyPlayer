//! The player top bar, OSD, start page and error text.

use super::*;

/// Average over the whole file, using the same MB as the file-size badge.
fn mb_per_minute(bytes: u64, seconds: f64) -> Option<f64> {
    if bytes == 0 || !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    let rate = bytes as f64 / (1024.0 * 1024.0) * 60.0 / seconds;
    rate.is_finite().then_some(rate)
}

/// Room each button after the title takes.
pub(super) const TITLE_BUTTON_W: f32 = 26.0;

/// Folder button after the title: shows the playing file in Finder or
/// Explorer (local files only).
pub(super) fn folder_button(ui: &mut egui::Ui, stage: Rect, left: f32, alpha: f32) -> bool {
    let r = Rect::from_center_size(pos2(left + 16.0, stage.top() + TOP_BAR_Y), vec2(26.0, 26.0));
    let resp = ui.interact(r, ui.scope_id().with("player_reveal"), Sense::click());
    let c = if resp.hovered() { ACCENT } else { TEXT_2 };
    icons::draw(ui.painter(), Icon::Folder, r.center(), 10.0, c.gamma_multiply(alpha));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tf("Show in folder ({}E)", &[&theme::CMD])).clicked()
}

/// Moves the playing file into the recycle bin (local files only).
pub(super) fn bin_button(ui: &mut egui::Ui, stage: Rect, left: f32, alpha: f32) -> bool {
    let r = Rect::from_center_size(pos2(left + 16.0, stage.top() + TOP_BAR_Y), vec2(26.0, 26.0));
    let resp = ui.interact(r, ui.scope_id().with("player_bin"), Sense::click());
    let red = Color32::from_rgb(0xFF, 0x45, 0x3A);
    if resp.hovered() {
        ui.painter().circle_filled(r.center(), 13.0, red.gamma_multiply(0.16 * alpha));
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let c = if resp.hovered() { red } else { TEXT_2 };
    icons::draw(ui.painter(), Icon::Trash, r.center(), 13.0, c.gamma_multiply(alpha));
    let key = if cfg!(target_os = "macos") { "⌘⌫" } else { "Delete" };
    resp.on_hover_text(tf("Move to the recycle bin ({})", &[&key])).clicked()
}

/// Star right after the title (only for files in the library).
pub(super) fn fav_button(ui: &mut egui::Ui, stage: Rect, title_right: f32, fav: bool, alpha: f32) -> bool {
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

    /// "‹ Library" floating glass pill at the top-left of the player.
pub(super) fn back_button(ui: &mut egui::Ui, stage: Rect, alpha: f32) -> bool {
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
pub(super) const TOP_BAR_Y: f32 = 24.0;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_top_bar(
    p: &egui::Painter,
    full: Rect,
    s: &crate::player::State,
    plays: i64,
    private: bool,
    alpha: f32,
    right_gap: f32,
    buttons: usize,
    show_title: bool,
    size: Option<u64>,
) -> f32 {
    let a = |c: Color32| c.gamma_multiply(alpha);
    let band = Rect::from_min_max(full.min, pos2(full.right(), full.top() + 64.0));
    theme::vertical_gradient(p, band, theme::scrim((140.0 * alpha) as u8), Color32::TRANSPARENT);
    let y = full.top() + TOP_BAR_Y;

    let mut tags: Vec<(String, bool)> = Vec::new();
    let rate = size.and_then(|bytes| mb_per_minute(bytes, s.duration));
    if let Some(value) = rate {
        let amount = if value < 0.1 { "<0.1".to_owned() } else { format!("{value:.1}") };
        tags.push((format!("{amount} {}", tr("MB/min")), false));
    }
    if let Some(bytes) = size {
        tags.push((crate::recycle_page::size_text(bytes as i64), false));
    }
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
    for (index, (t, green_dot)) in tags.iter().enumerate().rev() {
        let g = p.layout_no_wrap(t.clone(), font.clone(), a(Color32::from_white_alpha(205)));
        let dot_w = if *green_dot { 10.0 } else { 0.0 };
        let pw = g.size().x + 16.0 + dot_w;
        let pill = Rect::from_min_size(pos2(x - pw, y - 10.5), vec2(pw, 21.0));
        // The optional rate is drawn last. Keep existing controls accessible on narrow windows.
        if index == 0 && rate.is_some() {
            let reserved = if show_title { 140.0 } else { 108.0 };
            if pill.left() < full.left() + reserved + TITLE_BUTTON_W * buttons as f32 {
                break;
            }
        }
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

pub(super) fn draw_osd(p: &egui::Painter, full: Rect, text: &str, alpha: f32) {
    let font = FontId::proportional(12.5);
    let galley = p.layout_no_wrap(text.to_string(), font, Color32::WHITE.gamma_multiply(alpha));
    let size = galley.size() + vec2(28.0, 14.0);
    let rect = Rect::from_center_size(pos2(full.center().x, full.top() + 62.0), size);
    let radius = rect.height() / 2.0;
    p.rect_filled(rect, radius, theme::glass((214.0 * alpha) as u8));
    p.rect_stroke(rect, radius, Stroke::new(0.5, Color32::from_white_alpha((44.0 * alpha) as u8)), StrokeKind::Inside);
    p.galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

pub(super) enum EmptyAction {
    None,
    Open,
    AddFolder,
    Library,
    Recent(String),
    Settings,
}

pub(super) fn draw_empty_state(ui: &mut egui::Ui, full: Rect, recent: &[Entry], has_library: bool) -> EmptyAction {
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
        let (bottom, picked) = continue_shelf(ui, &p, full, c.x, frame.bottom(), recent);
        content_bottom = bottom;
        if let Some(path) = picked {
            action = EmptyAction::Recent(path);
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

/// "Continue watching": as many recent files as fit side by side. Returns the
/// shelf's bottom edge, and the file clicked.
fn continue_shelf(ui: &mut egui::Ui, p: &egui::Painter, full: Rect, center_x: f32, top: f32, recent: &[Entry]) -> (f32, Option<String>) {
    let mut picked = None;
    let shelf_w = 900.0f32.min(full.width() - 48.0);
    let gap = 12.0;
    let cols = (((shelf_w + gap) / (150.0 + gap)).floor() as usize).clamp(1, recent.len());
    let item_w = ((shelf_w - gap * (cols as f32 - 1.0)) / cols as f32).min(200.0);
    let row_w = item_w * cols as f32 + gap * (cols as f32 - 1.0);
    let row_left = center_x - row_w / 2.0;
    let top_y = top + 28.0;
    p.text(pos2(row_left + 2.0, top_y), Align2::LEFT_CENTER, tr("Continue watching"), FontId::proportional(13.0), theme::text());
    let thumb_h = 74.0;
    let card_y = top_y + 18.0;
    for (i, e) in recent.iter().take(cols).enumerate() {
        let x = row_left + i as f32 * (item_w + gap);
        let card = Rect::from_min_size(pos2(x, card_y), vec2(item_w, thumb_h + 40.0));
        if recent_card(ui, p, card, thumb_h, i, e) {
            picked = Some(e.path.clone());
        }
    }
    (card_y + thumb_h + 40.0, picked)
}

/// One recent file: poster, duration, progress, title and position.
fn recent_card(ui: &mut egui::Ui, p: &egui::Painter, card: Rect, thumb_h: f32, i: usize, e: &Entry) -> bool {
    let item_w = card.width();
    let thumb = Rect::from_min_size(card.min, vec2(item_w, thumb_h));
    let r = ui.interact(card, ui.scope_id().with(("recent", i)), Sense::click());
    let hovered = r.hovered();
    // Poster backdrop
    p.rect_filled(thumb, 12.0, theme::panel());
    p.rect_stroke(thumb, 12.0, Stroke::new(if hovered { 1.5 } else { 0.5 }, if hovered { ACCENT } else { theme::line() }), StrokeKind::Inside);
    if hovered {
        p.circle_filled(thumb.center(), 15.0, Color32::from_white_alpha(230));
        icons::draw(p, Icon::Play, thumb.center() + vec2(1.0, 0.0), 14.0, Color32::from_rgb(0x16, 0x16, 0x18));
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    } else {
        icons::draw(p, Icon::Play, thumb.center() + vec2(1.0, 0.0), 16.0, theme::text_3());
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
    let title = elide(p, &e.title, FontId::proportional(12.0), item_w - 4.0);
    p.text(pos2(card.left() + 2.0, thumb.bottom() + 14.0), Align2::LEFT_CENTER, title, FontId::proportional(12.0), theme::text());
    let sub = format!("{} / {}", fmt_time(e.position), fmt_time(e.duration));
    p.text(pos2(card.left() + 2.0, thumb.bottom() + 30.0), Align2::LEFT_CENTER, sub, FontId::monospace(10.0), theme::text_2());
    r.clicked()
}

pub(super) fn draw_error(p: &egui::Painter, full: Rect, err: &str) {
    let c = full.center();
    p.text(c - vec2(0.0, 14.0), Align2::CENTER_CENTER, tr("Couldn't load the playback engine"), FontId::proportional(15.0), theme::text());
    p.text(c + vec2(0.0, 12.0), Align2::CENTER_CENTER, err, FontId::monospace(11.0), theme::text_2());
}

impl App {
    /// Multi-view draws its own bar and per-slot controls; the title bar fades
    /// with them.
    pub(super) fn multi_titlebar(&mut self, ui: &mut egui::Ui, stage: Rect, now: f64, pointer: Option<egui::Pos2>) {
        let ctx = ui.ctx().clone();
        self.quick.close();
        self.side.open = false;
        let mv_idle_in = HIDE_AFTER - (now - self.last_activity);
        let mv_show = mv_idle_in > 0.0 || pointer.is_some_and(|q| q.y < stage.top() + 50.0);
        let mv_tb_alpha = ctx.animate_bool_with_time(ui.scope_id().with("mv_titlebar"), mv_show, 0.15);
        crate::mac_open::set_titlebar_alpha(mv_tb_alpha, true);
        if mv_idle_in > 0.0 {
            ctx.request_repaint_after_secs(mv_idle_in as f32);
        }
    }

    /// Nothing playing: the library, or the start page.
    pub(super) fn show_idle_page(&mut self, ui: &mut egui::Ui, stage: Rect) {
        if self.show_library && !self.library_locked() && self.library.has_folders() {
            crate::mac_open::set_titlebar_alpha(1.0, false);
            self.library.lockable = self.lock.password.is_some();
            match self.library.show(ui, stage) {
                LibAction::Play(path) => self.pending_open.push(path),
                LibAction::PlayAt(path, at) => {
                    self.next_start = Some(NextStart::new(path.clone(), StartFrom::Favorite(at)));
                    self.pending_open.push(path);
                }
                LibAction::PlayAll(paths) => self.play_all(&paths),
                LibAction::AddFolder => self.add_folder_dialog(),
                LibAction::OpenFile => self.open_dialog(),
                LibAction::Settings => self.settings_overlay.open = true,
                LibAction::Home => self.show_library = false,
                LibAction::Lock => {
                    self.lock.unlocked = false;
                    self.show_library = false;
                }
                LibAction::None => {}
            }
        } else {
            crate::mac_open::set_titlebar_alpha(1.0, false);
            let hide = self.tracker.incognito || self.library_locked();
            let recent = if hide { &[][..] } else { &self.recent };
            match draw_empty_state(ui, stage, recent, self.library.has_folders()) {
                EmptyAction::Open => self.open_dialog(),
                EmptyAction::AddFolder => self.add_folder_dialog(),
                EmptyAction::Library => self.open_library(),
                EmptyAction::Recent(path) => self.pending_open.push(path),
                EmptyAction::Settings => self.settings_overlay.open = true,
                EmptyAction::None => {}
            }
        }
    }

    /// Back button, title, tags, the multi-view switch, and the buttons after the title.
    pub(super) fn draw_player_top_bar(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, s: &crate::player::State, stage: Rect, alpha: f32, frameless: bool) {
        let ctx = ui.ctx().clone();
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
        // The same setting as in Settings → Interface, kept at hand.
        let several = self.tracker.settings.multi_window;
        let (sw_left, flip) = multiview::switch(ui, pos2(sw_left - 16.0, sw_right.y), "multi_window_toggle", several, tr("Several windows"), alpha, TEXT);
        if flip {
            self.tracker.settings.multi_window = !several;
            self.tracker.save_settings();
            self.show_osd(&ctx, if several {
                tr("Several windows off: videos open in this window")
            } else {
                tr("Several windows on: opening a video starts another window (Ctrl/⌘+N for an empty one)")
            });
        }
        let right_gap = stage.right() - sw_left + 18.0;
        let local = crate::library_ui::is_local_file(&s.path);
        let buttons = usize::from(self.now.fav.is_some()) + 2 * usize::from(local);
        let show_title = frameless || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let title_right = draw_top_bar(painter, stage, s, plays, private, alpha, right_gap, buttons, show_title, self.now.size);
        let mut button_x = title_right;
        if let Some(fav) = self.now.fav {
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
        if local && bin_button(ui, stage, button_x + TITLE_BUTTON_W, alpha) {
            let ctx = ui.ctx().clone();
            self.bin_playing(&ctx);
        }
        if back_button(ui, stage, alpha) {
            // Stopping returns to the library; progress is saved on EndFile.
            if let Some(p) = &self.player {
                p.stop();
            }
            self.open_library();
        }
    }

    /// Everything over a playing video: top bar, control bar, prompts, quick
    /// settings and the edge handle. Returns how visible the window controls are.
    pub(super) fn draw_playback(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, lay: &FrameLayout, s: &crate::player::State, surface_hovered: bool) -> f32 {
        let ctx = ui.ctx().clone();
        let FrameLayout { full, stage, now, pointer, frameless, beside_sidebar, show_side, edge_handle, .. } = *lay;
        let mut window_controls_alpha = 0.0;
        let resume_hover = self.now.resume_prompt.is_some_and(|(_, at)| now - at <= RESUME_PROMPT_SECS);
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
        crate::mac_open::set_titlebar_alpha(if self.settings_overlay.open { 1.0 } else { top_alpha }, true);
        // Lift subtitles above the control bar while it's showing.
        // sub-margin-y is in mpv's 720-line script units; 22 is mpv's default.
        let margin = if bottom { 22 + (BAR_H / stage.height().max(1.0) * 720.0).round() as i32 } else { 22 };
        if margin != self.sub_margin {
            if let Some(p) = &self.player {
                p.mpv.set_property_string("sub-margin-y", &margin.to_string());
            }
            self.sub_margin = margin;
        }
        if !top && !bottom && (!frameless || (idle_in <= 0.0 && !beside_sidebar)) && surface_hovered {
            ctx.set_cursor_icon(CursorIcon::None);
        }
        if idle_in > 0.0 && (frameless || !s.paused) {
            ctx.request_repaint_after_secs(idle_in as f32);
        }

        if s.paused && !s.eof && !self.window.pip.on && !frameless {
            icons::draw(painter, Icon::Play, full.center(), 40.0, Color32::from_white_alpha(220));
        }
        if self.window.pip.on {
            if bottom_alpha > 0.0 {
                self.draw_pip_controls(ui, full, bottom_alpha);
            }
        } else if top_alpha > 0.0 {
            self.draw_player_top_bar(ui, painter, s, stage, top_alpha, frameless);
            if frameless {
                window_controls_alpha = top_alpha;
            }
        }
        if !self.window.pip.on && bottom_alpha > 0.0 {
            self.draw_controls(ui, stage, bottom_alpha);
        }
        if !frameless || bottom {
            self.draw_resume_prompt(ui, stage, now);
        }

        if self.quick.open {
            self.show_quick_panel(ui, stage, now);
        }

        // Edge handle: "‹" while paused opens the playlist, "›" closes it.
        let show_handle = !self.window.pip.on && if frameless {
            show_side || pointer.is_some_and(|p| edge_handle.contains(p))
        } else {
            self.side.open || s.paused
        };
        let ha = ctx.animate_bool_with_time(ui.scope_id().with("edge_handle"), show_handle, 0.15);
        if ha > 0.0 && self.side.drag_from.is_none()
            && draw_edge_handle(ui, stage, self.side.open, ha) {
                self.toggle_sidebar(&ctx);
            }
        window_controls_alpha
    }

    /// The on-screen message, faded out at the end of its life.
    pub(super) fn draw_osd_layer(&mut self, ctx: &egui::Context, painter: &egui::Painter, stage: Rect) {
        if let Some((text, at, life)) = &self.osd {
            let now = ctx.input(|i| i.time);
            let age = now - at;
            if age < *life {
                let a = ((life - age) / 0.2).min(1.0) as f32;
                draw_osd(painter, stage, text, a);
                ctx.request_repaint_after_secs(0.05);
            } else {
                self.osd = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mb_per_minute;

    #[test]
    fn average_size_uses_minutes_and_binary_megabytes() {
        assert_eq!(mb_per_minute(75 * 1024 * 1024, 90.0), Some(50.0));
        assert_eq!(mb_per_minute(0, 60.0), None);
        for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(mb_per_minute(1024, seconds), None);
        }
    }
}
