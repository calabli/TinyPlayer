//! Drawing the multi-view frame: videos, the drop hint, and hiding the cursor.

use super::*;

impl MultiView {
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &mut eframe::Frame,
        gpa: Option<&ProcAddr>,
        stage: Rect,
        main: &Player,
        main_texture: Option<TextureId>,
        playlist: &[(String, String)],
        chrome: bool,
        frameless: bool,
    ) -> Actions {
        let mut out = Actions::default();
        let ctx = ui.ctx().clone();
        self.reap(frame.gl().map(|g| g.as_ref()));
        let grid = Self::grid_rect(stage, frameless);
        self.grid = grid;
        // A pane that's gone no longer fills anything.
        let contents = self.layout.contents();
        self.filled.retain(|c| contents.contains(c));
        let p = ui.painter().clone();
        p.rect_filled(stage, 0.0, Color32::BLACK);

        if let Some(gpa) = gpa {
            for pane in self.panes.values_mut() {
                pane.ensure_gl(&ctx, frame, gpa, &mut self.spare);
            }
        }
        let ppp = ctx.pixels_per_point();
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        self.frameless_toolbar = frameless && pointer.is_some_and(|q| {
            let reveal_height = if self.frameless_toolbar { TOP_H } else { 8.0 };
            stage.contains(q) && q.y < stage.top() + reveal_height
        });
        let show_toolbar = !frameless || self.frameless_toolbar;

        // ---- One video filling the area ----
        if self.maximized.is_some() && self.max_slot().is_none() {
            self.exit_max(main);
        }
        if let Some((id, content)) = self.max_slot() {
            self.focus = content;
            let empty = self.is_empty(content, main);
            self.draw_video(&p, frame, content, grid, main_texture, ppp, empty);
            self.slot_chrome(ui, &p, id, content, grid, false, main, chrome, pointer, frameless);
            if frameless && chrome {
                self.floating_restore_pill(ui, &p, grid, main);
            }
            if show_toolbar {
                self.top_bar(ui, &p, stage, main, &mut out, frameless);
            }
            self.sync_sound(main);
            self.hide_cursor(&ctx, grid, main, chrome, pointer, frameless);
            self.drop_hint(&p, main);
            return out;
        }

        // ---- Leaves ----
        // ---- Leaves (videos, chrome, dividers) ----
        let (leaves, dividers) = self.layout.rects(grid);
        let floats = self.layout.floats.clone();
        let float_rects: Vec<Rect> = floats.iter().map(|f| Layout::float_rect(f, grid)).collect();
        let leaf_pointer = pointer.filter(|q| !float_rects.iter().any(|r| r.contains(*q)));
        for (_, content, r) in &leaves {
            let empty = self.is_empty(*content, main);
            self.draw_video(&p, frame, *content, *r, main_texture, ppp, empty);
        }
        for (id, content, r) in &leaves {
            self.slot_chrome(ui, &p, *id, *content, *r, false, main, chrome, leaf_pointer, frameless);
        }
        for d in &dividers {
            let resp = ui.interact(d.rect, ui.scope_id().with(("mv_div", d.split)), Sense::drag());
            let hot = (resp.hovered() && leaf_pointer.is_some()) || resp.dragged();
            if hot {
                ctx.set_cursor_icon(if d.dir == Dir::H { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
                p.rect_filled(d.rect, 0.0, theme::accent_alpha(150));
            }
            if resp.drag_started() {
                self.drag = Some(Drag::Divider(*d));
            }
        }
        // ---- Floats on top of everything ----
        for (f, r) in floats.iter().zip(float_rects.iter().copied()) {
            if !frameless {
                p.rect_filled(r.expand(1.0), 4.0, theme::line());
            }
            let empty = self.is_empty(f.content, main);
            self.draw_video(&p, frame, f.content, r, main_texture, ppp, empty);
            self.slot_chrome(ui, &p, f.id, f.content, r, true, main, chrome, pointer, frameless);
        }

        self.handle_drag(&ctx, &p, grid, pointer);
        if show_toolbar {
            self.top_bar(ui, &p, stage, main, &mut out, frameless);
        }
        self.add_menu(ui, playlist, &mut out);
        self.sync_sound(main);
        self.hide_cursor(&ctx, grid, main, chrome, pointer, frameless);
        self.drop_hint(&p, main);
        out
    }

    /// Outlines the slot that files being dragged in will go to.
    pub(super) fn drop_hint(&self, p: &egui::Painter, main: &Player) {
        let Some((id, content)) = self.drop_at.and_then(|q| self.slot_at(q)) else { return };
        let Some(r) = self.slot_rect(id) else { return };
        p.rect_filled(r, 3.0, theme::scrim(120));
        p.rect_stroke(r, 3.0, Stroke::new(3.0, ACCENT), StrokeKind::Inside);
        let text = if self.is_empty(content, main) { tr("Drop to play here") } else { tr("Drop to replace this video") };
        p.text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(16.0), TEXT);
    }

    /// Hides the pointer over a playing video once the mouse rests.
    pub(super) fn hide_cursor(&self, ctx: &egui::Context, area: Rect, main: &Player, chrome: bool, pointer: Option<Pos2>, frameless: bool) {
        if chrome || self.drag.is_some() || self.menu.is_some() || self.frameless_toolbar {
            return;
        }
        let Some(q) = pointer.filter(|q| area.contains(*q)) else { return };
        let Some((id, content)) = self.slot_at(q) else { return };
        if frameless && self.slot_rect(id).is_some_and(|r| q.y <= r.top() + HEADER_H + 6.0 || q.y >= r.bottom() - MINI_H - 24.0) {
            return;
        }
        let playing = self.player(content, main).is_some_and(|pl| frameless || (!pl.state.paused && !pl.state.eof));
        if playing {
            ctx.set_cursor_icon(CursorIcon::None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_video(&mut self, p: &egui::Painter, frame: &mut eframe::Frame, content: Content, r: Rect, main_tex: Option<TextureId>, ppp: f32, empty: bool) {
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let content = if empty { Content::Empty } else { content };
        match content {
            Content::Main => {
                if let Some(t) = main_tex {
                    p.image(t, r, uv, Color32::WHITE);
                }
            }
            Content::Pane(id) => {
                let Some(pane) = self.panes.get_mut(&id) else { return };
                if let Some(e) = &pane.error {
                    p.text(r.center(), Align2::CENTER_CENTER, e, FontId::proportional(12.0), TEXT_2);
                    return;
                }
                if pane.player.state.idle {
                    return;
                }
                if let (Some(video), Some(render), Some(gl)) = (&mut pane.video, &pane.render, frame.gl().cloned()) {
                    let px = [(r.width() * ppp).round() as i32, (r.height() * ppp).round() as i32];
                    if let Ok(t) = video.update(&gl, frame, render, px, None) {
                        p.image(t, r, uv, Color32::WHITE);
                    }
                }
            }
            Content::Empty => {
                p.rect_filled(r, 3.0, theme::panel());
                p.rect_stroke(r, 3.0, Stroke::new(1.0, Color32::from_rgb(0x30, 0x36, 0x3D)), StrokeKind::Inside);
                p.text(r.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, "+", FontId::proportional(24.0), TEXT_2);
                p.text(r.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, tr("Add a video"), FontId::proportional(13.0), TEXT_2);
                p.text(r.center() + vec2(0.0, 34.0), Align2::CENTER_CENTER, tr("Click or drop a file"), FontId::proportional(11.0), TEXT_3);
            }
        }
    }
}
