//! Dragging dividers and swapping slots.

use super::*;

pub(super) enum Drag {
    Divider(Divider),
    /// Dragging a slot's title to swap it with another.
    Swap { from: u32, start: Pos2, moved: bool },
    MoveFloat { id: u32, grab: egui::Vec2 },
    ResizeFloat { id: u32 },
}

impl MultiView {
    pub(super) fn handle_drag(&mut self, ctx: &egui::Context, p: &egui::Painter, grid: Rect, pointer: Option<Pos2>) {
        let Some(drag) = &mut self.drag else { return };
        let released = ctx.input(|i| !i.pointer.primary_down());
        let Some(q) = pointer.or_else(|| ctx.input(|i| i.pointer.interact_pos())) else {
            if released {
                self.drag = None;
            }
            return;
        };
        match drag {
            Drag::Divider(d) => {
                let ratio = match d.dir {
                    Dir::H => (q.x - d.area.left()) / d.area.width().max(1.0),
                    Dir::V => (q.y - d.area.top()) / d.area.height().max(1.0),
                };
                let split = d.split;
                self.layout.set_ratio(split, ratio);
                ctx.set_cursor_icon(if d.dir == Dir::H { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
            }
            Drag::Swap { from, start, moved } => {
                if (q - *start).length() > 6.0 {
                    *moved = true;
                }
                let from = *from;
                if *moved {
                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                    let (leaves, _) = self.layout.rects(grid);
                    if let Some((_, _, r)) = leaves.iter().find(|(id, _, r)| *id != from && r.contains(q)) {
                        p.rect_stroke(r.shrink(3.0), 3.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
                    }
                    if released
                        && let Some((to, _, _)) = leaves.iter().find(|(id, _, r)| *id != from && r.contains(q)) {
                            self.layout.swap(from, *to);
                        }
                }
            }
            Drag::MoveFloat { id, grab } => {
                let (id, grab) = (*id, *grab);
                if let Some(f) = self.layout.floats.iter().find(|f| f.id == id) {
                    let size = f.rect.size();
                    let min = q - grab;
                    let fx = (min.x - grid.left()) / grid.width().max(1.0);
                    let fy = (min.y - grid.top()) / grid.height().max(1.0);
                    self.layout.set_float_rect(id, Rect::from_min_size(pos2(fx, fy), size));
                }
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            Drag::ResizeFloat { id } => {
                let id = *id;
                if let Some(f) = self.layout.floats.iter().find(|f| f.id == id) {
                    let min = f.rect.min;
                    let fx = (q.x - grid.left()) / grid.width().max(1.0);
                    let fy = (q.y - grid.top()) / grid.height().max(1.0);
                    self.layout.set_float_rect(id, Rect::from_min_max(min, pos2(fx, fy)));
                }
                ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
            }
        }
        if released {
            self.drag = None;
        }
    }
}
