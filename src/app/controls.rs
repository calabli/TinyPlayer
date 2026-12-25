//! The bottom control bar and the "continue from" prompt.

use super::*;

/// Clamps `x` into `[lo, hi]`, or centers it when the item is wider than the track.
pub(super) fn clamp_inside(x: f32, lo: f32, hi: f32) -> f32 {
    if lo <= hi { x.clamp(lo, hi) } else { (lo + hi) * 0.5 }
}

/// Crisp white scrubber knob with subtle ambient shadow ring.
pub(super) fn knob(p: &egui::Painter, c: egui::Pos2, r: f32, alpha: f32) {
    p.circle_filled(c, r, Color32::WHITE.gamma_multiply(alpha));
    p.circle_stroke(c, r, Stroke::new(1.0, Color32::from_black_alpha((110.0 * alpha) as u8)));
}

pub(super) fn fmt_speed(s: f64) -> String {
    if (s * 10.0).fract().abs() < 1e-6 { format!("{s:.1}×") } else { format!("{s:.2}×") }
}

pub(super) fn playback_edges(stage: Rect, pointer: Option<egui::Pos2>, resume_prompt: bool) -> (bool, bool) {
    let Some(p) = pointer.filter(|p| stage.contains(*p)) else { return (false, false) };
    let bottom_height = BAR_H + if resume_prompt { 58.0 } else { 30.0 };
    (p.y < stage.top() + 50.0, p.y > stage.bottom() - bottom_height)
}

/// Hills along the top of the seek bar, `height` tall at the most, standing on
/// `base`. `heights` runs evenly from one end of the bar to the other.
fn draw_hills(p: &egui::Painter, heights: &[f32], bar: egui::Rangef, base: f32, height: f32, color: Color32) {
    let step = bar.span() / heights.len().max(1) as f32;
    let top = |i: usize| pos2(bar.min + (i as f32 + 0.5) * step, base - heights[i] * height);
    let mut i = 0;
    while i < heights.len() {
        if heights[i] <= 0.0 {
            i += 1;
            continue;
        }
        let end = (i..heights.len()).find(|&k| heights[k] <= 0.0).unwrap_or(heights.len());
        let mut mesh = egui::Mesh::default();
        for k in i..end {
            let at = top(k);
            let n = mesh.vertices.len() as u32;
            mesh.colored_vertex(at, color);
            mesh.colored_vertex(pos2(at.x, base), color);
            if k > i {
                mesh.add_triangle(n - 2, n - 1, n);
                mesh.add_triangle(n - 1, n, n + 1);
            }
        }
        p.add(mesh);
        // Meshes have hard edges; a line along the top is smoothed.
        p.line((i..end).map(top).collect(), Stroke::new(1.0, color));
        i = end;
    }
}

/// What the control bar's buttons asked for this frame, done once drawing ends.
#[derive(Default)]
pub(super) struct BarClicks {
    osd: Option<String>,
    prev: bool,
    next: bool,
    stop: bool,
    settings: bool,
    list: bool,
    pip: bool,
}

/// A round icon button on the control bar.
#[allow(clippy::too_many_arguments)]
fn bar_button(ui: &mut egui::Ui, painter: &egui::Painter, center: egui::Pos2, id: &str, icon: Icon, size: f32, enabled: bool, alpha: f32) -> bool {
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
    icons::draw(painter, icon, center, size, color.gamma_multiply(alpha));
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

impl App {
    /// Bottom HUD: full-width precision scrubber matching the video player width,
    /// above a floating obsidian glass control bar (time/volume/speed left, hero transport center, tools right).
    pub(super) fn draw_controls(&mut self, ui: &mut egui::Ui, chrome: Rect, alpha: f32) {
        let Some(player) = &self.player else { return };
        let s = player.state.clone();
        let painter = ui.painter().clone();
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

        let mut clicks = BarClicks::default();
        let line_y = bar.top() - 10.0;
        let cur = self.seek_preview.map_or(s.position, |f| f * s.duration);
        self.draw_seek_bar(ui, &painter, chrome, line_y, cur, &s, alpha);
        let pill = self.draw_bar_left(ui, &painter, bar, cur, &s, alpha, &mut clicks);
        self.draw_transport(ui, &painter, bar, &s, alpha, &mut clicks);
        self.draw_bar_right(ui, &painter, bar, alpha, &mut clicks);
        if self.speed_menu {
            self.draw_speed_menu(ui, &painter, pill, chrome.top(), &s, &mut clicks);
        }

        if let Some(t) = clicks.osd {
            self.show_osd(&ctx, t);
        }
        if clicks.settings {
            self.quick.toggle();
        }
        if clicks.list {
            self.toggle_sidebar(&ctx);
        }
        if clicks.stop
            && let Some(p) = &self.player {
                p.stop();
            }
        if clicks.prev {
            self.play_prev(&ctx);
        }
        if clicks.next {
            self.play_next(&ctx);
        }
        if clicks.pip {
            self.toggle_pip(&ctx);
        }
    }

    /// The full-width seek bar: buffered range, parts watched again and again,
    /// A-B loop, chapters, bookmarks, and the time and thumbnail where the pointer is.
    #[allow(clippy::too_many_arguments)]
    fn draw_seek_bar(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, chrome: Rect, line_y: f32, cur: f64, s: &crate::player::State, alpha: f32) {
        let Some(player) = &self.player else { return };
        let ctx = ui.ctx().clone();
        let a = |c: Color32| c.gamma_multiply(alpha);
        let track = Rect::from_min_max(pos2(chrome.left(), line_y - 9.0), pos2(chrome.right(), line_y + 9.0));
        if s.duration <= 0.0 || track.width() <= 12.0 {
            return;
        }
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
        let replayed = self.tracker.replayed().filter(|p| !p.is_empty());
        // How far the hills have risen, 0 to 1.
        let risen = ctx.animate_bool_with_time(ui.scope_id().with("replays"), hot, 0.12);
        if let Some(parts) = replayed {
            let height = egui::lerp(REPLAY_H..=REPLAY_HOT_H, risen);
            draw_hills(painter, &parts.heights, track.x_range(), line_y - thick / 2.0, height, a(REPLAY_COLOR.gamma_multiply(0.85)));
        }
        seg(track.left(), track.right(), Color32::from_white_alpha(62));
        seg(track.left(), at(s.cached_until / s.duration), Color32::from_white_alpha(105));
        seg(track.left(), at(frac), Color32::WHITE);
        if let Some(a_pos) = self.now.ab.a {
            let ax = at(a_pos / s.duration);
            if let Some(b_pos) = self.now.ab.b {
                seg(ax, at(b_pos / s.duration), AB_COLOR);
            }
            for t in [Some(a_pos), self.now.ab.b].into_iter().flatten() {
                let x = at(t / s.duration);
                painter.line_segment([pos2(x, line_y - 6.0), pos2(x, line_y + 6.0)], Stroke::new(2.0, a(AB_COLOR)));
            }
        }
        knob(painter, pos2(at(frac), line_y), if hot { 6.5 } else { 5.0 }, alpha);

        for t in self.now.marks.chapters.iter().map(|c| c.time).filter(|t| *t > 0.0) {
            let x = at(t / s.duration);
            painter.line_segment([pos2(x, line_y - 2.5), pos2(x, line_y + 2.5)], Stroke::new(1.5, a(Color32::from_black_alpha(190))));
        }
        for b in &self.now.marks.bookmarks {
            painter.circle_filled(pos2(at(b.time / s.duration), line_y), 3.2, a(BOOKMARK_COLOR));
        }

        let pointer_frac = tresp
            .hover_pos()
            .or(tresp.interact_pointer_pos())
            .map(|p| ((p.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64);
        if let Some(f) = pointer_frac {
            if hot {
                let mut time = fmt_time(f * s.duration);
                if replayed.is_some_and(|p| p.contains(f)) {
                    time = format!("{}  {time}", tr("Rewatched"));
                }
                let label = match self.now.marks.chapter_at(f * s.duration) {
                    Some(i) => format!("{}  {time}", self.now.marks.chapters[i].title),
                    None => time,
                };
                let g = painter.layout_no_wrap(label, FontId::monospace(11.0), TEXT);
                let x = clamp_inside(at(f), track.left() + g.size().x / 2.0 + 6.0, track.right() - g.size().x / 2.0 - 6.0);
                // Above the hills, if there are any.
                let lift = if replayed.is_some() { (REPLAY_HOT_H - 6.0) * risen } else { 0.0 };
                let r = Rect::from_center_size(pos2(x, line_y - 22.0 - lift), g.size() + vec2(14.0, 8.0));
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
            }
        }
    }

    /// Left of the bar: time, mute, volume and the speed pill. Returns the pill.
    #[allow(clippy::too_many_arguments)]
    fn draw_bar_left(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, bar: Rect, cur: f64, s: &crate::player::State, alpha: f32, clicks: &mut BarClicks) -> Rect {
        let Some(player) = &self.player else { return Rect::NOTHING };
        let ctx = ui.ctx().clone();
        let a = |c: Color32| c.gamma_multiply(alpha);
        let button = |ui: &mut egui::Ui, center: egui::Pos2, id: &str, icon: Icon, size: f32, enabled: bool| {
            bar_button(ui, painter, center, id, icon, size, enabled, alpha)
        };
        let cy = bar.center().y;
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
            knob(painter, pos2(vx, cy), if vresp.hovered() || vresp.dragged() { 5.5 } else { 4.5 }, alpha);
            if let Some(p) = vresp.interact_pointer_pos()
                && (vresp.dragged() || vresp.clicked()) {
                    let v = ((p.x - vol.left()) / vol.width()).clamp(0.0, 1.0) as f64 * 100.0;
                    player.set_volume(v);
                    clicks.osd = Some(format!("VOLUME  {}%", v.round()));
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
        pill
    }

    /// Middle of the bar: stop, previous, play/pause and next.
    #[allow(clippy::too_many_arguments)]
    fn draw_transport(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, bar: Rect, s: &crate::player::State, alpha: f32, clicks: &mut BarClicks) {
        let Some(player) = &self.player else { return };
        let ctx = ui.ctx().clone();
        let button = |ui: &mut egui::Ui, center: egui::Pos2, id: &str, icon: Icon, size: f32, enabled: bool| {
            bar_button(ui, painter, center, id, icon, size, enabled, alpha)
        };
        let cy = bar.center().y;
        let cx = bar.center().x;
        if bar.width() >= 540.0 && button(ui, pos2(cx - 72.0, cy), "stop", Icon::Stop, 14.0, true) {
            clicks.stop = true;
        }
        if button(ui, pos2(cx - 38.0, cy), "prev", Icon::Prev, 15.0, self.playlist.has_prev()) {
            clicks.prev = true;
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
        icons::draw(painter, pp_icon, icon_pos, 20.0, Color32::WHITE.gamma_multiply(alpha));
        if pp_resp.clicked() {
            player.toggle_pause();
        }
        if button(ui, pos2(cx + 38.0, cy), "next", Icon::Next, 15.0, self.playlist.has_next()) {
            clicks.next = true;
        }
    }

    /// Right of the bar: full screen, picture-in-picture, quick settings,
    /// playlist and subtitles.
    #[allow(clippy::too_many_arguments)]
    fn draw_bar_right(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, bar: Rect, alpha: f32, clicks: &mut BarClicks) {
        let Some(player) = &self.player else { return };
        let ctx = ui.ctx().clone();
        let a = |c: Color32| c.gamma_multiply(alpha);
        let button = |ui: &mut egui::Ui, center: egui::Pos2, id: &str, icon: Icon, size: f32, enabled: bool| {
            bar_button(ui, painter, center, id, icon, size, enabled, alpha)
        };
        let cy = bar.center().y;
        let mut rx = bar.right() - 26.0;
        let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if button(ui, pos2(rx, cy), "fs", if fs { Icon::ExitFullscreen } else { Icon::Fullscreen }, 15.0, true) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fs));
        }
        rx -= 34.0;
        if bar.width() >= WIDE_BAR {
            if button(ui, pos2(rx, cy), "pip", Icon::PictureInPicture, 16.0, true) {
                clicks.pip = true;
            }
            rx -= 34.0;
        }
        // Quick panel button (macOS Control Center inverted white active pill)
        let qp_c = pos2(rx, cy);
        if self.quick.open {
            let qr = ui.interact(Rect::from_center_size(qp_c, vec2(30.0, 30.0)), ui.scope_id().with("settings"), Sense::click());
            painter.circle_filled(qp_c, 14.0, Color32::WHITE.gamma_multiply(alpha));
            icons::draw(painter, Icon::Settings, qp_c, 15.5, Color32::from_rgb(0x16, 0x16, 0x18).gamma_multiply(alpha));
            if qr.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if qr.clicked() {
                clicks.settings = true;
            }
        } else if button(ui, qp_c, "settings", Icon::Settings, 16.0, true) {
            clicks.settings = true;
        }
        rx -= 34.0;
        let pl_c = pos2(rx, cy);
        if self.side.open {
            let pr = ui.interact(Rect::from_center_size(pl_c, vec2(30.0, 30.0)), ui.scope_id().with("playlist"), Sense::click());
            painter.circle_filled(pl_c, 14.0, Color32::WHITE.gamma_multiply(alpha));
            icons::draw(painter, Icon::List, pl_c, 15.5, Color32::from_rgb(0x16, 0x16, 0x18).gamma_multiply(alpha));
            if pr.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if pr.clicked() {
                clicks.list = true;
            }
        } else if button(ui, pl_c, "playlist", Icon::List, 16.0, true) {
            clicks.list = true;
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
                clicks.osd = Some("SUBTITLE  NEXT".into());
            }
        }
    }

    /// The speed menu, opening upward from the pill.
    #[allow(clippy::too_many_arguments)]
    fn draw_speed_menu(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, pill: Rect, full_top: f32, s: &crate::player::State, clicks: &mut BarClicks) {
        let Some(player) = &self.player else { return };
        let ctx = ui.ctx().clone();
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
                clicks.osd = Some(format!("SPEED  {}", fmt_speed(*sp)));
                self.speed_menu = false;
            }
        }
        let clicked_outside = ctx.input(|i| i.pointer.any_click())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !menu.contains(p) && !pill.contains(p));
        if clicked_outside {
            self.speed_menu = false;
        }
    }

    /// "Last watched 12:40  Resume Enter  Start over", above the control bar.
    pub(super) fn draw_resume_prompt(&mut self, ui: &mut egui::Ui, full: Rect, now: f64) {
        let Some((pos, shown_at)) = self.now.resume_prompt else { return };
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
            self.now.resume_prompt = None;
            let ctx = ui.ctx().clone();
            self.show_osd(&ctx, format!("RESUME  {}", fmt_time(pos)));
        } else if sr.clicked() {
            self.now.resume_prompt = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hills_stand_on_the_bar_where_their_part_is() {
        let mut heights = vec![0.0; 100];
        heights[20..30].fill(1.0);
        heights[60..64].fill(0.5);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_hills(ui.painter(), &heights, egui::Rangef::new(100.0, 1100.0), 200.0, 24.0, Color32::WHITE);
        });
        // Nothing here uploads them.
        out.textures_delta.clear();
        let hills: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| if let egui::Shape::Mesh(m) = &s.shape { Some(m) } else { None })
            .collect();
        assert_eq!(hills.len(), 2);
        assert!(hills.iter().all(|m| m.is_valid()));
        let bounds = |i: usize| hills[i].calc_bounds();
        assert_eq!((bounds(0).left(), bounds(0).right()), (305.0, 395.0));
        assert_eq!((bounds(0).top(), bounds(0).bottom()), (176.0, 200.0));
        assert_eq!((bounds(1).top(), bounds(1).bottom()), (188.0, 200.0));
    }
}
