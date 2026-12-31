//! Hand-drawn lists that scroll once they're taller than their place.

use eframe::egui::{self, Rect, Sense, pos2};

/// Draws `items` in `place`, scrolling if they don't fit. `items` draws from
/// the top of the rect it gets, which moves with the scrolling, and returns
/// the y it ended at.
pub fn scrolled(ui: &mut egui::Ui, place: Rect, id: impl std::hash::Hash + std::fmt::Debug, items: impl FnOnce(&mut egui::Ui, Rect) -> f32) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
        ui.shrink_clip_rect(place);
        egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
            let top = ui.max_rect().min;
            let end = items(ui, Rect::from_min_size(top, place.size()));
            ui.allocate_rect(Rect::from_min_max(top, pos2(top.x + 1.0, end.max(top.y))), Sense::hover());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;
    use std::cell::Cell;

    #[test]
    fn a_long_list_scrolls_to_its_last_row_and_a_short_one_stays_put() {
        let place = Rect::from_min_size(pos2(20.0, 30.0), vec2(200.0, 100.0));
        for (rows, expected) in [(20, -(20.0 * 30.0 - 100.0)), (3, 0.0)] {
            let ctx = egui::Context::default();
            let first_row = Cell::new(0.0);
            for frame in 0..90 {
                let events = match frame {
                    0 => vec![egui::Event::PointerMoved(place.center())],
                    1..10 => vec![egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -200.0), phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE, source: egui::MouseWheelSource::Unknown,
                    }],
                    _ => Vec::new(),
                };
                let input = egui::RawInput {
                    time: Some(f64::from(frame) / 60.0),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| scrolled(ui, place, "list", |_, r| {
                    first_row.set(r.top() - place.top());
                    r.top() + rows as f32 * 30.0
                }));
                out.textures_delta.clear();
            }
            assert!((first_row.get() - expected).abs() < 1.0, "{rows} rows: moved by {}", first_row.get());
        }
    }
}
