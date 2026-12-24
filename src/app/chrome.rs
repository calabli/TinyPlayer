//! The player top bar, OSD, start page and error text.

use super::*;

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
        let top_open = self.now.top_bar.menu_open(&ctx);
        let (top, bottom) = if frameless {
            (at_top || top_open, at_bottom || bottom_engaged)
        } else {
            let visible = s.paused || idle_in > 0.0 || at_top || at_bottom || bottom_engaged;
            (visible || top_open, visible)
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
