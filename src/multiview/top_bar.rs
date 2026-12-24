//! The multi-view top bar, the restore pill, and the add-video menu.

use super::*;

/// Playlist entries the add-video menu offers.
pub const MENU_ITEMS: usize = 10;

/// Width of the add-video menu.
pub(super) const MENU_W: f32 = 220.0;

pub fn switch_width(p: &egui::Painter, label: &str) -> f32 {
    34.0 + 8.0 + p.layout_no_wrap(label.to_string(), FontId::proportional(12.0), Color32::WHITE).size().x
}

/// A labeled switch ending at `right_center`. Returns (left edge, clicked).
pub fn switch(ui: &mut egui::Ui, right_center: Pos2, id: &str, on: bool, label: &str, alpha: f32, text_color: Color32) -> (f32, bool) {
    let p = ui.painter();
    let track = Rect::from_min_size(pos2(right_center.x - 34.0, right_center.y - 9.0), vec2(34.0, 18.0));
    let width = switch_width(p, label);
    let all = Rect::from_min_max(pos2(track.right() - width, track.top() - 4.0), pos2(track.right(), track.bottom() + 4.0));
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

pub(super) fn menu_item(ui: &mut egui::Ui, label: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, ACCENT);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let text = elide(ui.painter(), label, FontId::proportional(12.5), r.width() - 20.0);
    ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(12.5), if resp.hovered() { Color32::WHITE } else { theme::text() });
    resp.clicked()
}

impl MultiView {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui, p: &egui::Painter, stage: Rect, main: &Player, out: &mut Actions, frameless: bool) {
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
    pub(super) fn floating_restore_pill(&mut self, ui: &mut egui::Ui, p: &egui::Painter, grid: Rect, main: &Player) {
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

    pub(super) fn add_menu(&mut self, ui: &mut egui::Ui, playlist: &[(String, String)], out: &mut Actions) {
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
