//! The header and tool buttons over each slot.

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tool {
    SplitH,
    SplitV,
    Float,
    Dock,
    Close,
    Max,
    Restore,
    Fill,
    Unfill,
}

pub(super) fn tool_button(ui: &mut egui::Ui, p: &egui::Painter, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, tool: Tool, tip: &str) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let hot = resp.hovered();
    p.rect_filled(r, 3.0, if hot { ACCENT } else { Color32::from_black_alpha(150) });
    let c = r.center();
    let st = Stroke::new(1.3, Color32::WHITE);
    let box_ = Rect::from_center_size(c, vec2(12.0, 9.0));
    match tool {
        Tool::SplitH => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.line_segment([pos2(c.x, box_.top()), pos2(c.x, box_.bottom())], st);
        }
        Tool::SplitV => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.line_segment([pos2(box_.left(), c.y), pos2(box_.right(), c.y)], st);
        }
        Tool::Float => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.rect_filled(Rect::from_min_size(pos2(c.x + 0.5, c.y - 0.5), vec2(5.0, 4.0)), 0.0, Color32::WHITE);
        }
        Tool::Dock => {
            p.rect_stroke(box_, 1.0, st, StrokeKind::Middle);
            p.line_segment([pos2(c.x + 3.0, c.y - 2.5), pos2(c.x - 2.0, c.y + 2.5)], st);
            p.line_segment([pos2(c.x - 2.0, c.y + 2.5), pos2(c.x - 2.0, c.y - 0.5)], st);
            p.line_segment([pos2(c.x - 2.0, c.y + 2.5), pos2(c.x + 1.0, c.y + 2.5)], st);
        }
        Tool::Close => icons::draw(p, Icon::Close, c, 10.0, Color32::WHITE),
        Tool::Fill => icons::draw(p, Icon::Fullscreen, c, 11.0, Color32::WHITE),
        Tool::Unfill => icons::draw(p, Icon::ExitFullscreen, c, 11.0, Color32::WHITE),
        Tool::Max => draw_max_icon(p, c, false, Color32::WHITE),
        Tool::Restore => draw_max_icon(p, c, true, Color32::WHITE),
    }
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tip).clicked()
}

/// Icon for single-screen maximize (outer screen frame + diagonal expand)
/// or restore to multi-view (crisp 2×2 grid).
pub(super) fn draw_max_icon(p: &egui::Painter, c: Pos2, restore: bool, color: Color32) {
    if restore {
        let s = 4.2;
        let g = 1.6;
        for (dx, dy) in [(-s - g * 0.5, -s - g * 0.5), (g * 0.5, -s - g * 0.5), (-s - g * 0.5, g * 0.5), (g * 0.5, g * 0.5)] {
            p.rect_filled(Rect::from_min_size(c + vec2(dx, dy), vec2(s, s)), 1.0, color);
        }
    } else {
        let st = Stroke::new(1.3, color);
        let box_ = Rect::from_center_size(c, vec2(12.0, 9.5));
        p.rect_stroke(box_, 1.5, st, StrokeKind::Middle);
        // Inner expand corner marks (top-right and bottom-left).
        let (tr_, bl) = (box_.right_top() + vec2(-2.2, 2.2), box_.left_bottom() + vec2(2.2, -2.2));
        p.line_segment([tr_, tr_ + vec2(-3.0, 0.0)], st);
        p.line_segment([tr_, tr_ + vec2(0.0, 2.8)], st);
        p.line_segment([bl, bl + vec2(3.0, 0.0)], st);
        p.line_segment([bl, bl + vec2(0.0, -2.8)], st);
    }
}

/// The tooltip of the fill button.
pub(super) fn fill_tip(filled: bool) -> &'static str {
    if filled { tr("Fit the whole video (double-click)") } else { tr("Fill the slot (double-click)") }
}

impl MultiView {
    /// Focus outline, header (title + tools), mini control bar.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn slot_chrome(
        &mut self,
        ui: &mut egui::Ui,
        p: &egui::Painter,
        id: u32,
        content: Content,
        r: Rect,
        floating: bool,
        main: &Player,
        chrome: bool,
        pointer: Option<Pos2>,
        frameless: bool,
    ) {
        let ctx = ui.ctx().clone();
        let body = ui.interact(r, ui.scope_id().with(("mv_slot", id)), Sense::click());
        let hovered = pointer.is_some_and(|q| r.contains(q));
        let empty = self.is_empty(content, main);
        if body.clicked() {
            if empty {
                if self.menu.map(|(s, _)| s) == Some(id) {
                    self.menu = None;
                } else {
                    self.menu = Some((id, body.interact_pointer_pos().unwrap_or(r.center())));
                    self.menu_fresh = true;
                }
            } else {
                // Clicking a video focuses it and toggles play/pause; a
                // double-click toggles twice (no net change) and fills the slot.
                self.focus = content;
                self.menu = None;
                self.toggle_pause(content, main);
            }
        }
        // Double-click: the video fills its slot, or goes back.
        if body.double_clicked() && !empty {
            self.toggle_fill(content, main);
        }
        if empty {
            if hovered {
                p.rect_stroke(r, 3.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            // An empty slot can still be closed (if it isn't the last). The
            // main player's slot stays, to show its next video.
            if self.layout.slot_count() > 1 && hovered && content != Content::Main {
                let x = Rect::from_min_size(pos2(r.right() - 28.0, r.top() + 4.0), vec2(24.0, 20.0));
                if tool_button(ui, p, x, ("mv_close", id), Tool::Close, tr("Off")) {
                    self.close_slot(id);
                }
            }
            return;
        }
        let Some(s) = self.player(content, main).map(|pl| pl.state.clone()) else { return };
        let focused = self.focus == content;
        let at_top = hovered && pointer.is_some_and(|q| q.y <= r.top() + HEADER_H + 6.0);
        let at_bottom = hovered && pointer.is_some_and(|q| q.y >= r.bottom() - MINI_H - 24.0);
        if focused && (!frameless || at_top || at_bottom) {
            p.rect_stroke(r, 6.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
        }

        // ---- Header: title (drag to swap / move) and tools ----
        // Like the bar, it hides while the mouse rests.
        let show_header = if frameless { at_top } else { (hovered && chrome) || floating };
        if show_header {
            self.slot_header(ui, p, id, content, r, floating, main, &s.title);
        }
        if floating && (!frameless || at_bottom) {
            self.float_grip(ui, p, id, r);
        }

        // ---- Mini control bar ----
        // Each bar hides on its own once the mouse rests or leaves the video.
        let show_bar = if frameless {
            at_bottom || ["mv_seek", "mv_vol"].into_iter().any(|name| {
                let id = ui.scope_id().with((name, id));
                ctx.is_being_dragged(id) || ctx.drag_stopped_id() == Some(id)
            })
        } else if self.hide_bars {
            at_bottom
        } else {
            (hovered && chrome) || at_bottom || s.paused
        };
        if !show_bar || r.height() < MINI_H + HEADER_H {
            return;
        }
        self.mini_bar(ui, p, id, content, r, main, &s, focused);
    }

    /// The header over a slot: its title (drag to swap or move) and tools.
    #[allow(clippy::too_many_arguments)]
    fn slot_header(&mut self, ui: &mut egui::Ui, p: &egui::Painter, id: u32, content: Content, r: Rect, floating: bool, main: &Player, title: &str) {
        let ctx = ui.ctx().clone();
        let head = Rect::from_min_size(r.min, vec2(r.width(), HEADER_H));
        p.rect_filled(head, 0.0, theme::glass(195));
        let tools = self.tool_list(content, floating);
        let tools_w = tools.len() as f32 * 26.0 + 4.0;
        let title_w = (r.width() - tools_w - 16.0).max(20.0);
        let title = elide(p, title, FontId::proportional(12.0), title_w);
        p.text(pos2(r.left() + 8.0, head.center().y), Align2::LEFT_CENTER, title, FontId::proportional(12.0), TEXT);
        let grab = Rect::from_min_size(head.min, vec2((r.width() - tools_w).max(10.0), HEADER_H));
        let gr = ui.interact(grab, ui.scope_id().with(("mv_grab", id)), Sense::click_and_drag());
        if gr.hovered() {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        if gr.drag_started() {
            let start = gr.interact_pointer_pos().unwrap_or(r.center());
            self.drag = Some(if floating {
                Drag::MoveFloat { id, grab: start - r.min }
            } else {
                Drag::Swap { from: id, start, moved: false }
            });
        }
        if gr.clicked() {
            self.focus = content;
        }
        let mut x = r.right() - 4.0 - tools.len() as f32 * 26.0;
        for (tool, tip) in tools {
            let br = Rect::from_min_size(pos2(x, head.top() + 3.0), vec2(24.0, 20.0));
            if tool_button(ui, p, br, ("mv_tool", id, tool as u8), tool, tip) {
                match tool {
                    Tool::SplitH => {
                        self.layout.split(id, Dir::H);
                    }
                    Tool::SplitV => {
                        self.layout.split(id, Dir::V);
                    }
                    Tool::Float => {
                        self.layout.float(id);
                    }
                    Tool::Dock => {
                        let beside = self.layout.find(self.focus).filter(|_| self.focus != content);
                        self.layout.dock(id, beside);
                    }
                    Tool::Close => self.clear_slot(id, content, main),
                    Tool::Max | Tool::Restore => self.toggle_max(content, main),
                    Tool::Fill | Tool::Unfill => self.toggle_fill(content, main),
                }
            }
            x += 26.0;
        }
    }

    /// Resizes a floating slot from its bottom-right corner.
    fn float_grip(&mut self, ui: &mut egui::Ui, p: &egui::Painter, id: u32, r: Rect) {
        let ctx = ui.ctx().clone();
        // Resize from the bottom-right corner.
        let grip = Rect::from_min_size(r.max - vec2(14.0, 14.0), vec2(14.0, 14.0));
        let g = ui.interact(grip, ui.scope_id().with(("mv_grip", id)), Sense::drag());
        p.add(egui::Shape::convex_polygon(
            vec![grip.right_top(), grip.right_bottom(), grip.left_bottom()],
            Color32::from_white_alpha(if g.hovered() { 200 } else { 110 }),
            Stroke::NONE,
        ));
        if g.hovered() || g.dragged() {
            ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
        }
        if g.drag_started() {
            self.drag = Some(Drag::ResizeFloat { id });
        }
    }

    /// The small control bar along the bottom of a slot.
    #[allow(clippy::too_many_arguments)]
    fn mini_bar(&mut self, ui: &mut egui::Ui, p: &egui::Painter, id: u32, content: Content, r: Rect, main: &Player, s: &crate::player::State, focused: bool) {
        let ctx = ui.ctx().clone();
        let bar = Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - MINI_H - 6.0), pos2(r.right() - 8.0, r.bottom() - 6.0));
        p.rect_filled(bar, 12.0, theme::glass(206));
        p.rect_stroke(bar, 12.0, theme::glass_stroke(), StrokeKind::Inside);
        let cy = bar.center().y;
        let mut x = bar.left() + 6.0;
        // Play / pause
        let pp = Rect::from_center_size(pos2(x + 11.0, cy), vec2(22.0, 22.0));
        let ppr = ui.interact(pp, ui.scope_id().with(("mv_pp", id)), Sense::click());
        icons::draw(p, if s.paused || s.eof { Icon::Play } else { Icon::Pause }, pp.center(), 13.0, if ppr.hovered() { ACCENT } else { TEXT });
        if ppr.clicked() {
            self.toggle_pause(content, main);
            self.focus = content;
        }
        x += 26.0;
        let narrow = r.width() < 300.0;
        let vol_w = if narrow { 0.0 } else { 56.0 };
        let time_txt = format!("{} / {}", fmt_time(s.position), fmt_time(s.duration));
        let time_w = if narrow { 0.0 } else { 92.0 };
        let fs_w = 24.0;
        let max_w = 26.0;
        let right_w = 22.0 + vol_w + if narrow { 0.0 } else { 34.0 } + fs_w + max_w;
        // Progress
        let track = Rect::from_min_max(pos2(x, cy - 8.0), pos2(bar.right() - right_w - time_w - 10.0, cy + 8.0));
        if track.width() > 20.0 && s.duration > 0.0 {
            let tr_ = ui.interact(track, ui.scope_id().with(("mv_seek", id)), Sense::click_and_drag());
            let f = (s.position / s.duration).clamp(0.0, 1.0) as f32;
            p.line_segment([pos2(track.left(), cy), pos2(track.right(), cy)], Stroke::new(3.0, Color32::from_white_alpha(50)));
            p.line_segment([pos2(track.left(), cy), pos2(track.left() + f * track.width(), cy)], Stroke::new(3.0, if focused { ACCENT } else { TEXT }));
            if tr_.hovered() || tr_.dragged() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if let Some(q) = tr_.interact_pointer_pos() {
                let t = ((q.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64 * s.duration;
                if tr_.dragged() {
                    self.seek_to(content, main, t, false);
                }
                if tr_.drag_stopped() || tr_.clicked() {
                    self.seek_to(content, main, t, true);
                    self.focus = content;
                }
            }
        }
        if !narrow {
            p.text(pos2(track.right() + 8.0, cy), Align2::LEFT_CENTER, time_txt, FontId::monospace(10.0), TEXT);
        }
        // Mute + volume
        let mut vx = bar.right() - right_w;
        let mute = Rect::from_center_size(pos2(vx + 11.0, cy), vec2(22.0, 22.0));
        let mr = ui.interact(mute, ui.scope_id().with(("mv_mute", id)), Sense::click());
        let vicon = if s.muted || s.volume <= 0.0 { Icon::Muted } else { Icon::Volume };
        icons::draw(p, vicon, mute.center(), 13.0, if mr.hovered() { ACCENT } else { TEXT });
        if mr.clicked() {
            if let Some(pl) = self.player(content, main) {
                pl.toggle_mute();
            }
            self.focus = content;
        }
        vx += 24.0;
        if !narrow {
            let vol = Rect::from_min_size(pos2(vx, cy - 8.0), vec2(vol_w, 16.0));
            let vr = ui.interact(vol, ui.scope_id().with(("mv_vol", id)), Sense::click_and_drag());
            let frac = if s.muted { 0.0 } else { (s.volume / 100.0).clamp(0.0, 1.0) as f32 };
            p.line_segment([pos2(vol.left(), cy), pos2(vol.right(), cy)], Stroke::new(3.0, Color32::from_white_alpha(50)));
            p.line_segment([pos2(vol.left(), cy), pos2(vol.left() + frac * vol.width(), cy)], Stroke::new(3.0, TEXT));
            if let Some(q) = vr.interact_pointer_pos()
                && (vr.dragged() || vr.clicked())
                    && let Some(pl) = self.player(content, main) {
                        pl.set_volume(((q.x - vol.left()) / vol.width()).clamp(0.0, 1.0) as f64 * 100.0);
                    }
            if vr.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            let pct = if s.muted { tr("Mute").to_string() } else { format!("{}%", s.volume.round()) };
            p.text(pos2(vol.right() + 6.0, cy), Align2::LEFT_CENTER, pct, FontId::monospace(10.0), TEXT_2);
        }
        // Fill the slot, cropping the black bars, or fit back
        let fs = Rect::from_center_size(pos2(bar.right() - max_w - fs_w / 2.0 - 2.0, cy), vec2(22.0, 22.0));
        let fr = ui.interact(fs, ui.scope_id().with(("mv_fs", id)), Sense::click());
        let filled = self.is_filled(content);
        icons::draw(p, if filled { Icon::ExitFullscreen } else { Icon::Fullscreen }, fs.center(), 13.0, if fr.hovered() { ACCENT } else { TEXT });
        if fr.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if fr.on_hover_text(fill_tip(filled)).clicked() {
            self.toggle_fill(content, main);
        }
        // Maximize this screen to occupy the entire player, or restore back to multi-view
        let is_max = self.maximized == Some(content);
        let mx = Rect::from_center_size(pos2(bar.right() - max_w / 2.0 - 2.0, cy), vec2(22.0, 22.0));
        let mr_max = ui.interact(mx, ui.scope_id().with(("mv_max_bar", id)), Sense::click());
        if is_max {
            p.rect_filled(mx, 5.0, theme::accent_alpha(40));
            p.rect_stroke(mx, 5.0, theme::accent_stroke(130), StrokeKind::Inside);
        } else if mr_max.hovered() {
            p.rect_filled(mx, 5.0, Color32::from_white_alpha(20));
        }
        draw_max_icon(p, mx.center(), is_max, if is_max || mr_max.hovered() { ACCENT } else { TEXT });
        if mr_max.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let max_tip = if is_max { tr("Restore (Esc)") } else { tr("Enlarge in the window") };
        if mr_max.on_hover_text(max_tip).clicked() {
            self.toggle_max(content, main);
        }
    }

    pub(super) fn tool_list(&self, content: Content, floating: bool) -> Vec<(Tool, &'static str)> {
        let mut v = Vec::new();
        let fill = if self.is_filled(content) { Tool::Unfill } else { Tool::Fill };
        if self.maximized.is_some() {
            v.push((Tool::Restore, tr("Restore (Esc)")));
            v.push((fill, fill_tip(fill == Tool::Unfill)));
            v.push((Tool::Close, tr("Close video")));
            return v;
        }
        v.push((fill, fill_tip(fill == Tool::Unfill)));
        v.push((Tool::Max, tr("Enlarge in the window")));
        if floating {
            v.push((Tool::Dock, tr("Put back in the layout")));
        } else {
            if self.layout.can_add() {
                v.push((Tool::SplitH, tr("Split left / right")));
                v.push((Tool::SplitV, tr("Split top / bottom")));
            }
            v.push((Tool::Float, tr("Float as a small window")));
        }
        // Stops the video; the slot goes back to "add video".
        v.push((Tool::Close, tr("Close video")));
        v
    }
}
