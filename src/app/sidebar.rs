//! The playlist sidebar, its chapters and bookmarks tab, and the edge handle.

use super::*;
use super::playlist_metadata::{PlaylistMetadata, Sort, SortBy, Totals};

/// The playlist sidebar's state.
pub(super) struct Sidebar {
    pub(super) open: bool,
    /// While frameless, the sidebar stays out until this time.
    pub(super) reveal_until: f64,
    /// Stable identity and queue revision captured at drag start.
    pub(super) drag_from: Option<(playlist::EntryId, u64)>,
    /// Where it was drawn last frame; nothing while hidden.
    pub(super) rect: Rect,
    pub(super) scroll: f32,
    /// Shows chapters and bookmarks instead of the playlist.
    pub(super) marks: bool,
    pub(super) scroll_to_current: bool,
    pub(super) metadata: PlaylistMetadata,
    popup: Option<egui::Id>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            open: false,
            reveal_until: 0.0,
            drag_from: None,
            rect: Rect::NOTHING,
            scroll: 0.0,
            marks: false,
            scroll_to_current: false,
            metadata: PlaylistMetadata::default(),
            popup: None,
        }
    }
}

pub(super) const ROW_H: f32 = 36.0;

pub(super) fn edge_handle_rect(stage: Rect) -> Rect {
    Rect::from_min_size(
        pos2(stage.right() - SIDEBAR_HANDLE_W, stage.center().y - 30.0),
        vec2(SIDEBAR_HANDLE_W, 60.0),
    )
}

/// A small tab on the right edge of the video, vertically centered.
/// Shows "‹" (open playlist) or "›" (close it). Returns true when clicked.
pub(super) fn draw_edge_handle(ui: &mut egui::Ui, stage: Rect, open: bool, alpha: f32) -> bool {
    let rect = edge_handle_rect(stage);
    let resp = ui.interact(rect, ui.scope_id().with("edge_handle_btn"), Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    let radius = egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 };
    p.rect_filled(rect, radius, theme::scrim(((if hovered { 220.0 } else { 160.0 }) * alpha) as u8));
    p.rect_stroke(rect, radius, Stroke::new(0.5, theme::accent_alpha((60.0 * alpha) as u8)), StrokeKind::Inside);
    let c = rect.center();
    let dir = if open { 1.0 } else { -1.0 };
    let color = (if hovered { ACCENT } else { TEXT }).gamma_multiply(alpha);
    let stroke = Stroke::new(1.8, color);
    p.line_segment([pos2(c.x - dir * 3.5, c.y - 7.0), pos2(c.x + dir * 3.5, c.y)], stroke);
    p.line_segment([pos2(c.x + dir * 3.5, c.y), pos2(c.x - dir * 3.5, c.y + 7.0)], stroke);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

pub(super) enum SideAction {
    Play(usize),
    Remove(usize),
    Move(usize, usize),
    ToggleShuffle,
    CycleLoop,
    Sort(Sort),
    QueueNext(usize),
}

impl App {
    pub(super) fn frame_layout(&self, ui: &egui::Ui, full: Rect) -> FrameLayout {
        let ctx = ui.ctx();
        // The playlist sidebar floats over the video (the video never resizes);
        // only the chrome (bars, OSD, prompts) moves aside to stay visible.
        let frameless = self.window.frameless && !self.window.pip.on;
        let (now, pointer) = ctx.input(|i| (i.time, i.pointer.hover_pos()));
        let max_side_w = SIDEBAR_W.min(full.width() * 0.5);
        let edge_handle = edge_handle_rect(full);
        let beside_sidebar = pointer.is_some_and(|p| {
            edge_handle.contains(p)
                || (self.side.rect.is_positive()
                    && (self.side.rect.contains(p)
                        || edge_handle.translate(vec2(self.side.rect.left() - full.right(), 0.0)).contains(p)))
        });
        let side_left = self.side.reveal_until - now;
        let popup_open = self.side.popup.is_some_and(|id| egui::Popup::is_id_open(ctx, id));
        let show_side = self.side.open
            && (!frameless || beside_sidebar || self.side.drag_from.is_some() || side_left > 0.0 || popup_open);
        if frameless && show_side && side_left > 0.0 {
            ctx.request_repaint_after_secs(side_left as f32);
        }
        let side_t = ctx.animate_bool_with_time(ui.scope_id().with("sidebar"), show_side, 0.18);
        let side_w = (SIDEBAR_W * side_t).min(max_side_w).round();
        let stage = Rect::from_min_max(full.min, pos2(full.right() - side_w, full.bottom()));
        FrameLayout { full, stage, now, pointer, frameless, beside_sidebar, show_side, edge_handle, side_t }
    }

    pub(super) fn draw_frame_sidebar(&mut self, ui: &mut egui::Ui, lay: &FrameLayout) {
        if lay.full.right() - lay.stage.right() > 0.5 {
            let side = Rect::from_min_max(pos2(lay.stage.right(), lay.full.top()), lay.full.max);
            self.draw_sidebar(ui, side, lay.side_t);
        } else {
            self.side.rect = Rect::NOTHING;
        }
    }

    pub(super) fn draw_sidebar(&mut self, ui: &mut egui::Ui, side: Rect, t: f32) {
        let ctx = ui.ctx().clone();
        let p = ui.painter_at(side);
        self.side.rect = side;
        p.rect_filled(side, 0.0, theme::glass(226));
        p.line_segment([side.left_top(), side.left_bottom()], Stroke::new(0.5, Color32::from_white_alpha(38)));
        let a = t.clamp(0.0, 1.0);
        let left = side.left();
        let right = side.right();
        let mut action: Option<SideAction> = None;

        let hy = side.top() + 26.0;
        self.side_tabs(ui, &p, side, hy, a);
        if self.side.marks {
            self.draw_marks(ui, side, a);
            return;
        }
        let loop_mode = self.playlist.loop_mode;
        let header_btn = |ui: &mut egui::Ui, cx: f32, id: &str, icon: Icon, on: bool| -> bool {
            let r = Rect::from_center_size(pos2(cx, hy), vec2(28.0, 28.0));
            let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
            let c = if on { ACCENT } else if resp.hovered() { TEXT } else { TEXT_3.lerp_to_gamma(TEXT_2, 0.5) };
            if resp.hovered() {
                p.circle_filled(r.center(), 14.0, theme::accent_alpha(16));
            }
            icons::draw(&p, icon, r.center(), 14.0, c.gamma_multiply(a));
            resp.clicked()
        };
        let loop_icon = if loop_mode == LoopMode::One { Icon::RepeatOne } else { Icon::Repeat };
        if header_btn(ui, right - 24.0, "pl_loop", loop_icon, loop_mode != LoopMode::Off) {
            action = Some(SideAction::CycleLoop);
        }
        if header_btn(ui, right - 54.0, "pl_shuffle", Icon::Shuffle, self.playlist.shuffle()) {
            action = Some(SideAction::ToggleShuffle);
        }

        if self.playlist.len() > 0 {
            self.playlist_toolbar(ui, side, a, &mut action);
        }
        self.playlist_rows(ui, side, a, &mut action);
        p.text(
            pos2(left + 16.0, side.bottom() - 17.0),
            Align2::LEFT_CENTER,
            tr("Right-click to queue next · Drag to reorder"),
            FontId::proportional(10.0),
            TEXT_3.gamma_multiply(a),
        );

        self.apply_side_action(&ctx, action);
    }

    fn playlist_toolbar(&mut self, ui: &mut egui::Ui, side: Rect, alpha: f32, action: &mut Option<SideAction>) {
        let painter = ui.painter_at(side);
        let y = side.top() + 59.0;
        let font = FontId::proportional(11.0);
        let label = if self.side.metadata.sorting() { tr("Cancel sorting") } else { tr("Sort playlist") };
        let galley = painter.layout_no_wrap(label.to_owned(), font.clone(), TEXT_2);
        let rect = Rect::from_min_size(pos2(side.left() + 12.0, y - 10.0), vec2(galley.size().x + 20.0, 20.0));
        let sortable = self.playlist.len() >= 2;
        let totals = self.side.metadata.totals(&self.playlist);
        let room = side.right() - 36.0 - if sortable { rect.right() + 8.0 } else { side.left() + 12.0 };
        self.playlist_totals(ui, &painter, pos2(side.right() - 36.0, y), room, totals, alpha);
        if !sortable {
            return;
        }
        let resp = ui.interact(rect.intersect(side), ui.scope_id().with("pl_sort"), Sense::click());
        if resp.hovered() {
            painter.rect_filled(rect, 5.0, theme::accent_alpha(16));
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        painter.text(pos2(rect.left() + 6.0, y), Align2::LEFT_CENTER, label, font.clone(), TEXT_2.gamma_multiply(alpha));
        if self.side.metadata.sorting() {
            if resp.clicked() {
                self.side.metadata.cancel_sort();
            }
            return;
        }
        if egui::Popup::menu(&resp).show(|ui| {
            for (by, ascending, descending) in [
                (SortBy::Name, tr("Name (A–Z)"), tr("Name (Z–A)")),
                (SortBy::Size, tr("Size (smallest first)"), tr("Size (largest first)")),
                (SortBy::Duration, tr("Duration (shortest first)"), tr("Duration (longest first)")),
            ] {
                for (text, descending) in [(ascending, false), (descending, true)] {
                    if ui.button(text).clicked() {
                        *action = Some(SideAction::Sort(Sort { by, descending }));
                        ui.close();
                    }
                }
            }
        }).is_some() {
            self.side.popup = Some(egui::Popup::default_response_id(&resp));
        }
    }

    /// The whole list's duration and size, above the duration column, with
    /// the details on hover. Leaves out the size when there's no room.
    fn playlist_totals(&self, ui: &mut egui::Ui, painter: &egui::Painter, right_center: egui::Pos2, room: f32, t: Totals, alpha: f32) {
        let font = FontId::proportional(11.0);
        let more = if t.measuring { " …" } else { "" };
        let duration = fmt_time(t.seconds);
        let size = crate::recycle_page::size_text(t.bytes as i64);
        let full = format!("{duration}  ·  {size}{more}");
        let mut galley = painter.layout_no_wrap(full, font.clone(), TEXT_3);
        if galley.size().x > room {
            galley = painter.layout_no_wrap(format!("{duration}{more}"), font, TEXT_3);
        }
        let rect = Align2::RIGHT_CENTER.anchor_size(right_center, galley.size());
        painter.galley(rect.min, galley, TEXT_3.gamma_multiply(alpha));
        let resp = ui.interact(rect, ui.scope_id().with("pl_totals"), Sense::hover());
        resp.on_hover_ui(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let line = |ui: &mut egui::Ui, text: String| {
                ui.label(egui::RichText::new(text).size(11.5).color(TEXT_2));
            };
            line(ui, tf("{} files", &[&self.playlist.len()]));
            line(ui, tf("Total duration {}", &[&duration]));
            line(ui, tf("Total size {}", &[&size]));
            if t.unknown > 0 {
                let note = if t.measuring {
                    tf("Still measuring {} files", &[&t.unknown])
                } else {
                    tf("{} files left out: duration or size unknown", &[&t.unknown])
                };
                ui.label(egui::RichText::new(note).size(11.0).color(TEXT_3));
            }
        });
    }

    /// The Playlist / Marks switch at the top.
    fn side_tabs(&mut self, ui: &mut egui::Ui, p: &egui::Painter, side: Rect, hy: f32, a: f32) {
        let ctx = ui.ctx().clone();
        let left = side.left();
        let n = self.playlist.len();
        let seg_w = (side.width() - 86.0).clamp(0.0, 188.0);
        let seg = Rect::from_min_size(pos2(left + 12.0, hy - 13.0), vec2(seg_w, 26.0));
        p.rect_filled(seg, 9.0, Color32::from_black_alpha(78));
        p.rect_stroke(seg, 9.0, Stroke::new(0.5, Color32::from_white_alpha(24)), StrokeKind::Inside);
        let tabs = [(false, format!("{} · {n}", tr("Playlist"))), (true, format!("{} · {}", tr("Marks"), self.now.marks.len()))];
        for (idx, (marks, label)) in tabs.into_iter().enumerate() {
            let on = self.side.marks == marks;
            let tab_w = ((seg_w - 4.0) / 2.0).max(0.0);
            let r = Rect::from_min_size(seg.min + vec2(2.0 + idx as f32 * tab_w, 2.0), vec2(tab_w, 22.0));
            let resp = ui.interact(r, ui.scope_id().with(("side_tab", marks)), Sense::click());
            if on {
                p.rect_filled(r, 7.0, Color32::from_white_alpha((52.0 * a) as u8));
            }
            p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if on { Color32::WHITE } else if resp.hovered() { TEXT } else { TEXT_2 });
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                self.side.marks = marks;
                self.side.scroll = 0.0;
            }
        }
    }

    fn scroll_playlist(&mut self, height: f32) {
        let n = self.playlist.len();
        let max_scroll = (n as f32 * ROW_H - height).max(0.0);
        if self.side.scroll_to_current {
            if let Some(c) = self.playlist.current {
                let top = c as f32 * ROW_H;
                if top < self.side.scroll {
                    self.side.scroll = top;
                } else if top + ROW_H > self.side.scroll + height {
                    self.side.scroll = top + ROW_H - height;
                }
            }
            self.side.scroll_to_current = false;
        }
        self.side.scroll = self.side.scroll.clamp(0.0, max_scroll);
    }

    /// Draw the visible rows and record interactions for the end of the frame.
    fn playlist_rows(&mut self, ui: &mut egui::Ui, side: Rect, a: f32, action: &mut Option<SideAction>) {
        let ctx = ui.ctx().clone();
        let left = side.left();
        let right = side.right();
        let n = self.playlist.len();
        let list = Rect::from_min_max(pos2(left, side.top() + 74.0), pos2(right, side.bottom() - 34.0));
        self.scroll_playlist(list.height().max(0.0));
        let lp = ui.painter_at(list.intersect(side));

        if n == 0 {
            lp.text(list.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, tr("Playlist is empty"), FontId::proportional(13.0), TEXT_2.gamma_multiply(a));
            lp.text(list.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, tr("Drop files or folders to play"), FontId::proportional(11.0), TEXT_3.gamma_multiply(a));
        }

        let generation = self.playlist.generation();
        self.side.drag_from = self.side.drag_from.filter(|&(_, rev)| rev == generation);
        let dragging = self.side.drag_from.is_some();
        // Index column grows with the number of digits (e.g. 20001 items).
        let idx_w = (n.max(10).to_string().len() as f32 * 7.5 + 14.0).max(30.0);
        let start = ((self.side.scroll / ROW_H).floor() as usize).min(n);
        let end = (((self.side.scroll + list.height().max(0.0)) / ROW_H).ceil() as usize).min(n);
        self.side.metadata.request_visible(&ctx, &self.playlist.items[start..end], &self.playlist.items);
        let next_up = self.playlist.next_up();
        for i in start..end {
            let y = list.top() + i as f32 * ROW_H - self.side.scroll;
            let row = Rect::from_min_size(pos2(left, y), vec2(side.width(), ROW_H));
            let resp = ui.interact(row.intersect(list).intersect(side), ui.scope_id().with(("pl_row", self.playlist.items[i].id)), Sense::click_and_drag());
            let current = self.playlist.current == Some(i);
            let queued = next_up == Some(i);
            let being_dragged = self.side.drag_from == Some((self.playlist.items[i].id, generation));

            if current {
                lp.rect_filled(row, 0.0, theme::accent_alpha(14));
                lp.line_segment([row.left_top(), row.left_bottom()], Stroke::new(2.0, ACCENT.gamma_multiply(a)));
            } else if resp.hovered() && !dragging {
                lp.rect_filled(row, 0.0, Color32::from_white_alpha(6));
            }
            let fade = if being_dragged { 0.4 } else { a };
            let cy = row.center().y;
            if queued {
                icons::draw(&lp, Icon::Next, pos2(left + 23.0, cy), 12.0, ACCENT.gamma_multiply(fade));
            } else {
                lp.text(pos2(left + 16.0, cy), Align2::LEFT_CENTER, format!("{:02}", i + 1),
                    FontId::monospace(11.0), (if current { ACCENT } else { TEXT_3 }).gamma_multiply(fade));
            }
            let close_rect = Rect::from_center_size(pos2(right - 20.0, cy), vec2(24.0, 24.0));
            let row_hot = !dragging && (resp.hovered() || ui.rect_contains_pointer(close_rect));
            let title_w = (side.width() - 16.0 - idx_w - 100.0).max(0.0);
            let item = &self.playlist.items[i];
            let title = elide(&lp, &item.title, FontId::proportional(12.0), title_w);
            lp.text(
                pos2(left + 16.0 + idx_w, cy),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(12.0),
                (if current { TEXT } else { TEXT_2 }).gamma_multiply(fade),
            );
            let duration = self.side.metadata.duration(&item.path).map_or_else(|| "—".to_owned(), fmt_time);
            lp.text(pos2(right - 36.0, cy), Align2::RIGHT_CENTER, duration,
                FontId::monospace(11.0), TEXT_2.gamma_multiply(fade));

            if row_hot && side.contains(close_rect.center()) {
                let cresp = ui.interact(close_rect.intersect(list), ui.scope_id().with(("pl_rm", item.id)), Sense::click());
                icons::draw(&lp, Icon::Close, close_rect.center(), 12.0, if cresp.hovered() { ACCENT } else { TEXT_3 });
                if cresp.clicked() {
                    *action = Some(SideAction::Remove(i));
                }
            }

            if !current && resp.context_menu(|ui| {
                let label = if queued { tr("Cancel play next") } else { tr("Play next") };
                if ui.button(label).clicked() {
                    *action = Some(SideAction::QueueNext(i));
                    ui.close();
                }
            }).is_some() {
                self.side.popup = Some(egui::Popup::default_response_id(&resp));
            }

            let popup_open = self.side.popup.is_some_and(|id| egui::Popup::is_id_open(&ctx, id));
            let resp = if dragging || popup_open || !resp.hovered() {
                resp
            } else {
                let item = &self.playlist.items[i];
                let size = self.side.metadata.size(&ctx, &item.path);
                let duration = self.side.metadata.duration(&item.path);
                let (title, path) = (item.title.clone(), item.path.clone());
                resp.on_hover_ui(|ui| row_details(ui, &title, &path, size, duration))
            };

            if resp.drag_started() {
                self.side.drag_from = Some((self.playlist.items[i].id, generation));
            } else if resp.clicked() && action.is_none() {
                *action = Some(SideAction::Play(i));
            }
            if resp.hovered() || resp.dragged() {
                ctx.set_cursor_icon(if dragging { CursorIcon::Grabbing } else { CursorIcon::PointingHand });
            }
        }

        self.finish_playlist_drag(ui, list, action);
    }

    fn finish_playlist_drag(&mut self, ui: &egui::Ui, list: Rect, action: &mut Option<SideAction>) {
        if self.side.drag_from.is_none() { return; }
        let ctx = ui.ctx();
        let n = self.playlist.len();
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let lp = ui.painter_at(list);
        let left = list.left();
        let right = list.right();
        let drop_index = pointer.map(|p| {
            (((p.y - list.top() + self.side.scroll) / ROW_H) + 0.5).floor().clamp(0.0, n as f32) as usize
        });
        let released = ctx.input(|i| !i.pointer.primary_down());
        if let (Some((id, _)), Some(to)) = (self.side.drag_from, drop_index) {
            let y = list.top() + to as f32 * ROW_H - self.side.scroll;
            lp.line_segment([pos2(left + 8.0, y), pos2(right - 8.0, y)], Stroke::new(2.0, ACCENT));
            if released {
                let Some(from) = self.playlist.index_of(id) else { self.side.drag_from = None; return };
                let target = if to > from { to - 1 } else { to };
                *action = Some(SideAction::Move(from, target));
                self.side.drag_from = None;
            }
        } else if self.side.drag_from.is_some() && released {
            self.side.drag_from = None;
        }
    }

    /// Does what was clicked in the sidebar.
    fn apply_side_action(&mut self, ctx: &egui::Context, action: Option<SideAction>) {
        match action {
            Some(SideAction::Play(i)) => self.play_index(i),
            Some(SideAction::QueueNext(i)) => self.playlist.queue_next(i),
            Some(SideAction::Sort(sort)) => {
                if self.side.metadata.sort(ctx, &mut self.playlist, sort) {
                    self.side.scroll_to_current = true;
                }
            }
            Some(SideAction::Move(from, to)) => self.playlist.move_item(from, to),
            Some(SideAction::Remove(i)) => {
                if self.playlist.remove(i) {
                    match self.playlist.current {
                        Some(c) => self.play_index(c),
                        None => {
                            if let Some(pl) = &self.player {
                                pl.stop();
                            }
                        }
                    }
                }
            }
            Some(SideAction::ToggleShuffle) => {
                self.tracker.settings.shuffle = !self.tracker.settings.shuffle;
                self.tracker.save_settings();
                self.sync_playlist_settings();
                let on = self.tracker.settings.shuffle;
                self.show_osd(ctx, if on { "SHUFFLE  ON" } else { "SHUFFLE  OFF" });
            }
            Some(SideAction::CycleLoop) => {
                let next = self.tracker.settings.loop_mode.cycle();
                self.tracker.settings.loop_mode = next;
                self.tracker.save_settings();
                self.sync_playlist_settings();
                let label = match next {
                    LoopMode::Off => "LOOP  OFF",
                    LoopMode::All => "LOOP  ALL",
                    LoopMode::One => "LOOP  ONE",
                };
                self.show_osd(ctx, label);
            }
            None => {}
        }
    }

    /// The sidebar's other tab: chapters and bookmarks in time order.
    pub(super) fn draw_marks(&mut self, ui: &mut egui::Ui, side: Rect, a: f32) {
        let ctx = ui.ctx().clone();
        let left = side.left();
        let right = left + SIDEBAR_W;
        let p = ui.painter_at(side);
        let list = Rect::from_min_max(pos2(left, side.top() + 48.0), pos2(right, side.bottom() - 34.0));
        let lp = ui.painter_at(list.intersect(side));
        let rows = self.now.marks.rows();
        self.side.scroll = self.side.scroll.clamp(0.0, (rows.len() as f32 * ROW_H - list.height()).max(0.0));
        if rows.is_empty() {
            lp.text(list.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, tr("No chapters or bookmarks"), FontId::proportional(13.0), TEXT_2.gamma_multiply(a));
        }
        let pos = self.player.as_ref().map_or(0.0, |pl| pl.state.position);
        let current = marks::current_row(&rows, pos);
        let mut seek: Option<f64> = None;
        let mut remove: Option<i64> = None;
        for (i, row) in rows.iter().enumerate() {
            let y = list.top() + i as f32 * ROW_H - self.side.scroll;
            if y + ROW_H < list.top() || y > list.bottom() {
                continue;
            }
            let r = Rect::from_min_size(pos2(left, y), vec2(SIDEBAR_W, ROW_H));
            let resp = ui.interact(r.intersect(list), ui.scope_id().with(("mark_row", i)), Sense::click());
            let on = current == Some(i);
            if on {
                lp.rect_filled(r, 0.0, theme::accent_alpha(14));
                lp.line_segment([r.left_top(), r.left_bottom()], Stroke::new(2.0, ACCENT.gamma_multiply(a)));
            } else if resp.hovered() {
                lp.rect_filled(r, 0.0, Color32::from_white_alpha(6));
            }
            let cy = r.center().y;
            lp.text(pos2(left + 16.0, cy), Align2::LEFT_CENTER, fmt_time(row.time), FontId::monospace(11.0), (if on { ACCENT } else { TEXT_3 }).gamma_multiply(a));
            let title_x = left + 76.0;
            let mut title_w = right - title_x - 14.0;
            if row.bookmark.is_some() {
                icons::draw(&lp, Icon::StarFilled, pos2(title_x + 6.0, cy), 12.0, BOOKMARK_COLOR.gamma_multiply(a));
                title_w -= 18.0;
            }
            let close = Rect::from_center_size(pos2(right - 20.0, cy), vec2(24.0, 24.0));
            let hot = row.bookmark.is_some() && (resp.hovered() || ui.rect_contains_pointer(close));
            if hot {
                title_w -= 20.0;
            }
            let x = if row.bookmark.is_some() { title_x + 18.0 } else { title_x };
            let title = elide(&lp, &row.title, FontId::proportional(12.0), title_w);
            lp.text(pos2(x, cy), Align2::LEFT_CENTER, title, FontId::proportional(12.0), (if on { TEXT } else { TEXT_2 }).gamma_multiply(a));
            if hot {
                let cresp = ui.interact(close, ui.scope_id().with(("mark_rm", i)), Sense::click());
                icons::draw(&lp, Icon::Close, close.center(), 12.0, if cresp.hovered() { ACCENT } else { TEXT_3 });
                if cresp.clicked() {
                    remove = row.bookmark;
                }
            }
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() && remove.is_none() {
                seek = Some(row.time);
            }
        }
        let hint = tf("{}B to bookmark · G to hide", &[&theme::CMD]);
        p.text(pos2(left + 16.0, side.bottom() - 17.0), Align2::LEFT_CENTER, hint, FontId::proportional(10.0), TEXT_3.gamma_multiply(a));

        if let (Some(t), Some(pl)) = (seek, &self.player) {
            pl.seek_to(t, true);
        }
        if let (Some(id), Some(store), Some(key)) = (remove, &self.tracker.store, &self.now.marks.key) {
            store.remove_bookmark(id);
            self.now.marks.bookmarks = store.bookmarks(key);
        }
    }

    pub(super) fn toggle_sidebar(&mut self, ctx: &egui::Context) {
        self.side.open = !self.side.open;
        self.side.scroll_to_current = self.side.open;
        self.side.reveal_until = ctx.input(|i| i.time) + HIDE_AFTER;
        ctx.request_repaint();
        if !self.side.open {
            self.side.rect = Rect::NOTHING;
        }
    }

    /// Opens the sidebar on the playlist or the marks, or closes it if it's
    /// already showing that.
    pub(super) fn show_side(&mut self, ctx: &egui::Context, marks: bool) {
        if !self.side.open || self.side.marks == marks {
            self.toggle_sidebar(ctx);
        } else {
            self.side.reveal_until = ctx.input(|i| i.time) + HIDE_AFTER;
        }
        self.side.marks = marks;
    }
}

/// The hover card of a playlist row: the whole name, where it is, and its
/// size and length, as the row itself only has room for part of the name.
fn row_details(ui: &mut egui::Ui, title: &str, path: &str, size: Option<u64>, duration: Option<f64>) {
    ui.set_max_width(360.0);
    ui.spacing_mut().item_spacing.y = 4.0;
    let wrapped = |ui: &mut egui::Ui, text: egui::RichText| {
        ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Wrap));
    };
    wrapped(ui, egui::RichText::new(title).size(12.5).color(TEXT));
    let place = if path.contains("://") {
        Some(path.to_owned())
    } else {
        std::path::Path::new(path).parent().map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty())
    };
    if let Some(place) = place {
        wrapped(ui, egui::RichText::new(place).size(11.0).color(TEXT_3));
    }
    let facts = [
        size.map(|b| crate::recycle_page::size_text(b as i64)),
        duration.map(fmt_time),
    ];
    let facts = facts.into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
    if !facts.is_empty() {
        ui.label(egui::RichText::new(facts).size(11.0).color(TEXT_2).monospace());
    }
}
