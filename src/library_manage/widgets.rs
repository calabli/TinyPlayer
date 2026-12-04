//! Small buttons shared by the Manage pages.

use super::*;

/// Places a button leftward from `x`, which moves past it.
pub(super) fn button(ui: &mut egui::Ui, p: &egui::Painter, x: &mut f32, y: f32, id: &str, text: &str, primary: bool) -> bool {
    let width = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), theme::text()).size().x + 20.0;
    let r = Rect::from_min_size(pos2(*x - width, y - 13.0), vec2(width, 26.0));
    *x -= width + 8.0;
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    if primary {
        p.rect_filled(r, 6.0, ACCENT);
    } else {
        p.rect_stroke(r, 6.0, Stroke::new(0.5, if resp.hovered() { ACCENT } else { theme::line() }), StrokeKind::Inside);
    }
    let color = if primary { Color32::WHITE } else { theme::text() };
    p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), color);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

pub(super) fn toggle_button(ui: &mut egui::Ui, p: &egui::Painter, x: f32, y: f32, id: impl std::hash::Hash + std::fmt::Debug, text: &str, marked: bool) -> bool {
    let r = Rect::from_min_size(pos2(x - 88.0, y - 12.0), vec2(88.0, 24.0));
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let color = if marked { MARKED } else { ACCENT };
    p.rect_stroke(r, 5.0, Stroke::new(0.5, color), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(11.0), color);
    resp.clicked()
}

/// Places a pill rightward from `x`, which moves past it.
pub(super) fn chip(ui: &mut egui::Ui, p: &egui::Painter, x: &mut f32, y: f32, id: impl std::hash::Hash + std::fmt::Debug, text: &str, on: bool) -> bool {
    let width = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), theme::text()).size().x + 18.0;
    let r = Rect::from_min_size(pos2(*x, y - 12.0), vec2(width, 24.0));
    *x += width + 6.0;
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    if on {
        p.rect_filled(r, 12.0, theme::accent_alpha(36));
    }
    p.rect_stroke(r, 12.0, Stroke::new(0.5, if on || resp.hovered() { ACCENT } else { theme::line() }), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), if on { ACCENT } else { theme::text_2() });
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}
