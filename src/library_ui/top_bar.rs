//! The top bar (search, mode switch, buttons) and the scan status line.

use super::*;

/// Right-aligned text button ending at `right_center`. Returns (left edge, clicked).
pub(super) fn text_btn(ui: &mut egui::Ui, p: &egui::Painter, right_center: egui::Pos2, id: &str, text: &str, color: Color32) -> (f32, bool) {
    let g = p.layout_no_wrap(text.to_string(), FontId::proportional(13.0), color);
    let r = Rect::from_min_size(pos2(right_center.x - g.size().x, right_center.y - g.size().y / 2.0), g.size());
    let resp = ui.interact(r.expand2(vec2(8.0, 6.0)), ui.scope_id().with(id), Sense::click());
    let c = if resp.hovered() { theme::text() } else { color };
    p.text(r.min, Align2::LEFT_TOP, text, FontId::proportional(13.0), c);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    (r.left(), resp.clicked())
}

pub(super) fn time_left(secs: f64) -> String {
    let minutes = (secs / 60.0).ceil() as u64;
    if minutes < 1 {
        tr("Less than a minute left").to_string()
    } else if minutes < 60 {
        tf("About {} min left", &[&minutes])
    } else {
        tf("About {} h {} min left", &[&(minutes / 60), &(minutes % 60)])
    }
}

pub(super) fn search_icon(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    p.circle_stroke(c - vec2(1.5, 1.5), 5.0, Stroke::new(1.4, color));
    p.line_segment([c + vec2(2.2, 2.2), c + vec2(5.5, 5.5)], Stroke::new(1.6, color));
}

impl LibraryView {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui, p: &egui::Painter, top: Rect) -> Option<Action> {
        let mut action = None;
        p.rect_filled(top, 0.0, theme::panel());
        p.line_segment([top.left_bottom(), top.right_bottom()], Stroke::new(0.5, theme::line()));
        p.text(pos2(top.left() + 20.0, top.center().y), Align2::LEFT_CENTER, "TinyPlayer", FontId::proportional(13.5), theme::text());

        let search_w = (top.width() - NAV_W - 730.0).clamp(120.0, 380.0);
        let search_rect = Rect::from_min_size(pos2(top.left() + NAV_W + 16.0, top.center().y - 14.0), vec2(search_w, 28.0));
        p.rect_filled(search_rect, 9.0, theme::surface());
        p.rect_stroke(search_rect, 9.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
        search_icon(p, pos2(search_rect.left() + 14.0, search_rect.center().y), theme::text_3());
        let edit_rect = Rect::from_min_max(search_rect.min + vec2(30.0, 5.0), search_rect.max - vec2(12.0, 5.0));
        let mut search_resp = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(edit_rect), |ui| {
            search_resp = Some(
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(tr("Search titles, tags, folders"))
                        .frame(egui::Frame::NONE)
                        .text_color(theme::text())
                        .font(FontId::proportional(13.0))
                        .desired_width(edit_rect.width()),
                ),
            );
        });
        if let Some(r) = &search_resp {
            if ui.ctx().input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
                r.request_focus();
            }
            // TextEdit drops focus on Esc itself, so check lost_focus too.
            if (r.has_focus() || r.lost_focus()) && ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                self.search.clear();
                r.surrender_focus();
            }
            if r.changed() && !self.search.is_empty() && self.mode == Mode::Folders {
                // Searching is a grid thing; switch so results are visible.
                self.mode = Mode::Grid;
            }
        }

        // Native macOS Segmented Control: Library | Folders | Manage
        let seg = Rect::from_min_size(pos2(search_rect.right() + 16.0, top.center().y - 14.0), vec2(198.0, 28.0));
        p.rect_filled(seg, 9.0, theme::surface());
        p.rect_stroke(seg, 9.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
        for (i, (mode, label)) in [(Mode::Grid, tr("Library")), (Mode::Folders, tr("Folders")), (Mode::Manage, tr("Manage"))].into_iter().enumerate() {
            let r = Rect::from_min_size(seg.min + vec2(3.0 + i as f32 * 64.0, 3.0), vec2(64.0, 22.0));
            let resp = ui.interact(r, ui.scope_id().with(("mode", i)), Sense::click());
            let on = self.mode == mode;
            if on {
                let active_bg = if theme::is_light() { Color32::WHITE } else { Color32::from_white_alpha(44) };
                p.rect_filled(r, 7.0, active_bg);
                p.rect_stroke(r, 7.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
            }
            let c = if on || resp.hovered() { theme::text() } else { theme::text_2() };
            p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.0), c);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                self.mode = mode;
            }
        }

        // Right side.
        let rx = top.right() - 20.0;
        let gear = Rect::from_center_size(pos2(rx - 12.0, top.center().y), vec2(30.0, 30.0));
        let g = ui.interact(gear, ui.scope_id().with("lib_settings"), Sense::click());
        icons::draw(p, Icon::Settings, gear.center(), 16.0, if g.hovered() { ACCENT } else { theme::text_2() });
        if g.clicked() {
            action = Some(Action::Settings);
        }
        let (open_left, open_clicked) = text_btn(ui, p, pos2(rx - 40.0, top.center().y), "lib_open", tr("Open file"), theme::text_2());
        if open_clicked {
            action = Some(Action::OpenFile);
        }
        // Apple Blue filled pill button for "+ Add folder"
        let add_g = p.layout_no_wrap(tr("+ Add folder").into(), FontId::proportional(12.0), Color32::WHITE);
        let add_w = add_g.size().x + 20.0;
        let add_r = Rect::from_min_size(pos2(open_left - 18.0 - add_w, top.center().y - 13.0), vec2(add_w, 26.0));
        let add_resp = ui.interact(add_r, ui.scope_id().with("lib_add"), Sense::click());
        let add_bg = if add_resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.14) } else { ACCENT };
        p.rect_filled(add_r, 8.0, add_bg);
        p.text(add_r.center(), Align2::CENTER_CENTER, tr("+ Add folder"), FontId::proportional(12.0), Color32::WHITE);
        if add_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if add_resp.clicked() {
            action = Some(Action::AddFolder);
        }
        let add_left = add_r.left();
        let (home_left, home_clicked) = text_btn(ui, p, pos2(add_left - 20.0, top.center().y), "lib_home", tr("Player"), theme::text_2());
        if home_clicked {
            action = Some(Action::Home);
        }
        if self.lockable {
            let (_, lock_clicked) = text_btn(ui, p, pos2(home_left - 20.0, top.center().y), "lib_lock", tr("Lock"), theme::text_2());
            if lock_clicked {
                action = Some(Action::Lock);
            }
        }
        action
    }

    /// Shows what's running in the background. Returns the height it took.
    pub(super) fn status_bar(&self, ui: &mut egui::Ui, p: &egui::Painter, rect: Rect) -> f32 {
        const H: f32 = 30.0;
        let note = |text: &str| {
            let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - H), rect.max);
            p.rect_filled(bar, 0.0, theme::panel());
            p.text(pos2(bar.left() + 18.0, bar.center().y), Align2::LEFT_CENTER,
                text, FontId::proportional(12.0), theme::text_2());
            H
        };
        if self.work.failed {
            return note(self.maintenance_warning.map_or_else(|| tr("Couldn't finish scanning the library"), tr));
        }
        let (text, fraction) = match (self.work.scanned, self.work.probing) {
            (_, Some((done, total))) if done < total => {
                let left = self.work.started.and_then(|(at, first)| {
                    let (secs, finished) = (at.elapsed().as_secs_f64(), done.saturating_sub(first));
                    (secs >= 3.0 && finished >= 3).then(|| (total - done) as f64 * secs / finished as f64)
                });
                let percent = done * 100 / total.max(1);
                let text = tf("Processing videos {} / {} · {}%", &[&done, &total, &percent]);
                let text = left.map_or(text.clone(), |secs| format!("{text} · {}", time_left(secs)));
                (text, Some(done as f32 / total.max(1) as f32))
            }
            (Some(found), _) => (tf("Scanning folders, found {} videos", &[&found]), None),
            _ => return self.maintenance_warning.map_or(0.0, |text| note(tr(text))),
        };
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - H), rect.max);
        p.rect_filled(bar, 0.0, theme::panel());
        p.line_segment([bar.left_top(), bar.right_top()], Stroke::new(0.5, theme::line()));
        p.text(pos2(bar.left() + 18.0, bar.center().y), Align2::LEFT_CENTER, text, FontId::proportional(12.0), theme::text_2());
        let track = Rect::from_min_max(pos2(bar.right() - 260.0, bar.center().y - 2.0), pos2(bar.right() - 18.0, bar.center().y + 2.0));
        p.rect_filled(track, 2.0, theme::line());
        match fraction {
            Some(f) => {
                let fill = Rect::from_min_max(track.min, pos2(track.left() + track.width() * f, track.bottom()));
                p.rect_filled(fill, 2.0, ACCENT);
            }
            None => {
                // No total yet, so a piece of the bar slides along instead.
                let t = ui.input(|i| i.time) as f32 % 1.6 / 1.6;
                let width = track.width() * 0.25;
                let left = track.left() + (track.width() - width) * t;
                p.rect_filled(Rect::from_min_size(pos2(left, track.top()), vec2(width, track.height())), 2.0, ACCENT);
                ui.ctx().request_repaint_after_secs(0.05);
            }
        }
        H
    }
}
