//! One video card or folder card in the grid.

use super::*;

pub(super) enum CardEvent {
    Play(String),
    /// Play from the moment it was favorited at.
    PlayAt(String, f64),
    OpenFolder(FolderLoc),
    PlayFolder(FolderLoc),
    CheckFolder(FolderLoc),
    TagFilter(String),
    EditTags(i64, egui::Pos2),
    RemoveTag(i64, String),
    Favorite(i64, egui::Pos2),
    Reveal(String),
    /// Take a video out of the library, or put it back.
    SetHidden(i64, bool),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_card(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    card: Rect,
    thumb: Rect,
    v: &Video,
    tex: Option<egui::TextureId>,
    rank: Option<usize>,
    mark: Option<f64>,
    hide_history: bool,
) -> Option<CardEvent> {
    let mut ev = None;
    let resp = ui.interact(thumb, ui.scope_id().with(("card", v.id)), Sense::click());
    let hovered = resp.hovered() || ui.rect_contains_pointer(thumb);

    match tex {
        Some(t) => {
            p.image(t, thumb, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            p.rect_filled(thumb, 10.0, placeholder_color(v.id));
            let label = if v.duration > 0.0 { "" } else { tr("Generating…") };
            p.text(thumb.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), theme::text_3());
        }
    }
    p.rect_stroke(thumb, 12.0, Stroke::new(if hovered { 1.5 } else { 0.5 }, if hovered { ACCENT } else { theme::line() }), StrokeKind::Inside);
    if hovered {
        p.rect_filled(thumb, 12.0, Color32::from_black_alpha(64));
        p.circle_filled(thumb.center(), 18.0, Color32::from_white_alpha(232));
        icons::draw(p, Icon::Play, thumb.center() + vec2(1.0, 0.0), 16.5, Color32::from_rgb(0x16, 0x16, 0x18));
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let progress = v.progress().filter(|_| !hide_history);
    let finished = progress.is_some_and(|x| x >= FINISHED);
    draw_thumb_badges(p, thumb, v, rank, progress, finished);
    if let Some(at) = mark {
        // Bottom-left: the moment it starts from.
        let g = p.layout_no_wrap(format!("★ {}", fmt_time(at)), FontId::monospace(10.0), TEXT);
        let r = Rect::from_min_size(pos2(thumb.left() + 8.0, thumb.bottom() - g.size().y - 14.0), g.size() + vec2(8.0, 4.0));
        p.rect_filled(r, 3.0, theme::scrim(200));
        p.galley(r.min + vec2(4.0, 2.0), g, Color32::from_rgb(0xFF, 0xD6, 0x0A));
    }

    // Top-right: favorite star (always shown once favorited).
    let fav = !v.collections.is_empty();
    let star = Rect::from_center_size(pos2(thumb.right() - 18.0, thumb.top() + 18.0), vec2(26.0, 26.0));
    if fav || hovered {
        let sr = ui.interact(star, ui.scope_id().with(("star", v.id)), Sense::click());
        p.circle_filled(star.center(), 13.0, theme::scrim(if sr.hovered() { 230 } else { 170 }));
        let icon = if fav { Icon::StarFilled } else { Icon::Star };
        let gold = Color32::from_rgb(0xFF, 0xD6, 0x0A);
        icons::draw(p, icon, star.center(), 14.0, if fav { gold } else if sr.hovered() { Color32::WHITE } else { TEXT });
        sr.clone().on_hover_text(if fav { tr("Favorited · click to manage") } else { tr("Favorite") });
        if sr.clicked() {
            ev = Some(CardEvent::Favorite(v.id, pos2(star.right() - 190.0, star.bottom() + 6.0)));
        }
    }

    // Title + plays.
    let ty = thumb.bottom() + 15.0;
    let plays = if v.plays > 0 && !hide_history { format!("▶ {}", v.plays) } else { String::new() };
    let plays_font = FontId::monospace(if rank.is_some() { 11.0 } else { 10.0 });
    let plays_w = if plays.is_empty() { 0.0 } else { p.layout_no_wrap(plays.clone(), plays_font.clone(), theme::text()).size().x + 8.0 };
    let title = elide(p, &v.title, FontId::proportional(13.0), card.width() - plays_w);
    p.text(pos2(card.left(), ty), Align2::LEFT_CENTER, title, FontId::proportional(13.0), if finished { theme::text_2() } else { theme::text() });
    if !plays.is_empty() {
        p.text(pos2(card.right(), ty), Align2::RIGHT_CENTER, plays, plays_font, if rank.is_some() { ACCENT } else { theme::text_3() });
    }

    let cy = thumb.bottom() + 38.0;
    if let Some(e) = card_tags(ui, p, card, cy, v) {
        ev = Some(e);
    }

    let play = || match mark {
        Some(at) => CardEvent::PlayAt(v.path.clone(), at),
        None => CardEvent::Play(v.path.clone()),
    };
    if resp.clicked() && ev.is_none() {
        ev = Some(play());
    }
    card_menu(&resp, v, card, thumb, cy, &mut ev, play);
    ev
}

/// Rank or resolution top-left, duration or "Watched" bottom-right, and the
/// progress line along the bottom.
fn draw_thumb_badges(p: &egui::Painter, thumb: Rect, v: &Video, rank: Option<usize>, progress: Option<f32>, finished: bool) {
    // Top-left: rank (most played) or resolution.
    let (badge, badge_bg) = match rank {
        Some(r) => (format!("#{r}"), if r <= 3 { ACCENT } else { theme::glass(210) }),
        None => (resolution_label(v.width, v.height), theme::glass(210)),
    };
    if !badge.is_empty() {
        let font = FontId::monospace(if rank.is_some() { 10.5 } else { 9.5 });
        let g = p.layout_no_wrap(badge, font, TEXT);
        let r = Rect::from_min_size(thumb.min + vec2(7.0, 7.0), g.size() + vec2(10.0, 5.0));
        p.rect_filled(r, 6.0, badge_bg);
        p.rect_stroke(r, 6.0, Stroke::new(1.0, Color32::from_white_alpha(26)), StrokeKind::Inside);
        p.galley(r.min + vec2(5.0, 2.5), g, Color32::WHITE);
    }
    let badge = if finished { tr("Watched").to_string() } else if v.duration > 0.0 { fmt_time(v.duration) } else { String::new() };
    if !badge.is_empty() {
        let g = p.layout_no_wrap(badge, FontId::monospace(10.0), TEXT);
        let r = Rect::from_min_size(thumb.right_bottom() - g.size() - vec2(12.0, 10.0), g.size() + vec2(8.0, 4.0));
        p.rect_filled(r, 3.0, theme::scrim(200));
        p.galley(r.min + vec2(4.0, 2.0), g, TEXT);
    }
    if let Some(f) = progress.filter(|_| !finished) {
        let y = thumb.bottom() - 1.5;
        p.line_segment([pos2(thumb.left(), y), pos2(thumb.right(), y)], Stroke::new(3.0, Color32::from_white_alpha(55)));
        p.line_segment([pos2(thumb.left(), y), pos2(thumb.left() + f * thumb.width(), y)], Stroke::new(3.0, Color32::WHITE));
    }
}

/// The tags under a card, and "+ Tag".
fn card_tags(ui: &mut egui::Ui, p: &egui::Painter, card: Rect, cy: f32, v: &Video) -> Option<CardEvent> {
    let mut ev = None;
    let mut x = card.left();
    for t in &v.tags {
        let g = p.layout_no_wrap(format!("#{t}"), FontId::proportional(11.0), theme::text_2());
        let r = Rect::from_min_size(pos2(x, cy - 9.0), g.size() + vec2(10.0, 4.0));
        if r.right() > card.right() - 44.0 {
            break;
        }
        let tr = ui.interact(r, ui.scope_id().with(("card_tag", v.id, t.as_str())), Sense::click());
        p.rect_filled(r, 3.0, if tr.hovered() { theme::accent_alpha(40) } else { theme::tint(14) });
        p.galley(r.min + vec2(5.0, 2.0), g, if tr.hovered() { ACCENT } else { theme::text_2() });
        if tr.clicked() {
            ev = Some(CardEvent::TagFilter(t.clone()));
        }
        x = r.right() + 5.0;
    }
    let add = Rect::from_min_size(pos2(x, cy - 9.0), vec2(42.0, 18.0));
    let ar = ui.interact(add, ui.scope_id().with(("card_add_tag", v.id)), Sense::click());
    p.text(add.left_center() + vec2(2.0, 0.0), Align2::LEFT_CENTER, tr("+ Tag"), FontId::proportional(11.0), if ar.hovered() { ACCENT } else { theme::text_3() });
    if ar.clicked() {
        ev = Some(CardEvent::EditTags(v.id, pos2(card.left(), cy + 12.0)));
    }
    ev
}

/// The right-click menu on a card.
fn card_menu(resp: &egui::Response, v: &Video, card: Rect, thumb: Rect, cy: f32, ev: &mut Option<CardEvent>, play: impl Fn() -> CardEvent) {
    let fav = !v.collections.is_empty();
    resp.context_menu(|ui| {
        if ui.button(tr("Play")).clicked() {
            *ev = Some(play());
            ui.close();
        }
        if ui.button(if fav { tr("Manage collections…") } else { tr("Add to collection…") }).clicked() {
            *ev = Some(CardEvent::Favorite(v.id, pos2(thumb.left() + 8.0, thumb.top() + 8.0)));
            ui.close();
        }
        if ui.button(tr("Add tag…")).clicked() {
            *ev = Some(CardEvent::EditTags(v.id, pos2(card.left(), cy + 12.0)));
            ui.close();
        }
        if !v.tags.is_empty() {
            ui.menu_button(tr("Remove tag"), |ui| {
                for t in &v.tags {
                    if ui.button(format!("#{t}")).clicked() {
                        *ev = Some(CardEvent::RemoveTag(v.id, t.clone()));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        let reveal = if cfg!(target_os = "macos") { tr("Show in Finder") } else { tr("Show in Explorer") };
        if ui.button(reveal).clicked() {
            *ev = Some(CardEvent::Reveal(v.path.clone()));
            ui.close();
        }
        let remove = if v.hidden { tr("Put back in the library") } else { tr("Remove from library (keeps the file)") };
        if ui.button(remove).clicked() {
            *ev = Some(CardEvent::SetHidden(v.id, !v.hidden));
            ui.close();
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_folder_card(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    card: Rect,
    thumb: Rect,
    name: &str,
    loc: &FolderLoc,
    covers: &[Option<egui::TextureId>],
    count: usize,
    total: f64,
    watched: usize,
) -> Option<CardEvent> {
    let mut ev = None;
    let id = (loc.root, loc.parts.join("/"));
    let resp = ui.interact(thumb, ui.scope_id().with(("folder_card", &id)), Sense::click());
    let hovered = resp.hovered();

    // 2×2 mosaic of the first videos inside.
    p.rect_filled(thumb, 6.0, theme::bg());
    let (w, h) = ((thumb.width() - 1.0) / 2.0, (thumb.height() - 1.0) / 2.0);
    for i in 0..4 {
        let cell = Rect::from_min_size(thumb.min + vec2((i % 2) as f32 * (w + 1.0), (i / 2) as f32 * (h + 1.0)), vec2(w, h));
        match covers.get(i).copied().flatten() {
            Some(t) => {
                p.image(t, cell, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                p.rect_filled(cell, 0.0, theme::panel());
            }
        }
    }
    let bg = Rect::from_min_size(thumb.right_bottom() - vec2(64.0, 26.0), vec2(56.0, 18.0));
    p.rect_filled(bg, 3.0, theme::scrim(210));
    icons::draw(p, Icon::Folder, pos2(bg.left() + 13.0, bg.center().y), 11.0, TEXT);
    p.text(pos2(bg.right() - 6.0, bg.center().y), Align2::RIGHT_CENTER, count.to_string(), FontId::monospace(10.0), TEXT);
    if count > 0 && watched > 0 {
        let f = watched as f32 / count as f32;
        let y = thumb.bottom() - 1.5;
        p.line_segment([pos2(thumb.left(), y), pos2(thumb.right(), y)], Stroke::new(3.0, Color32::from_white_alpha(50)));
        p.line_segment([pos2(thumb.left(), y), pos2(thumb.left() + f * thumb.width(), y)], Stroke::new(3.0, ACCENT));
    }
    if hovered {
        p.rect_stroke(thumb, 6.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let ty = thumb.bottom() + 15.0;
    p.text(pos2(card.left(), ty), Align2::LEFT_CENTER, elide(p, name, FontId::proportional(13.0), card.width()), FontId::proportional(13.0), theme::text());
    let mut meta = fmt_time(total);
    if count > 0 && watched > 0 {
        meta.push_str(&tf(" · watched {}/{}", &[&watched, &count]));
    }
    p.text(pos2(card.left(), thumb.bottom() + 36.0), Align2::LEFT_CENTER, meta, FontId::monospace(10.0), theme::text_3());

    if resp.clicked() {
        ev = Some(CardEvent::OpenFolder(loc.clone()));
    }
    resp.context_menu(|ui| {
        if ui.button(tr("Open")).clicked() {
            ev = Some(CardEvent::OpenFolder(loc.clone()));
            ui.close();
        }
        if ui.button(tr("Play all")).clicked() {
            ev = Some(CardEvent::PlayFolder(loc.clone()));
            ui.close();
        }
        if ui.button(tr("Check this folder for duplicates")).clicked() {
            ev = Some(CardEvent::CheckFolder(loc.clone()));
            ui.close();
        }
    });
    ev
}

pub(super) fn resolution_label(w: i64, h: i64) -> String {
    if w <= 0 || h <= 0 {
        return String::new();
    }
    match h.min(w) {
        x if x >= 2160 => "4K".into(),
        x if x >= 1440 => "2K".into(),
        x if x >= 1080 => "1080P".into(),
        x if x >= 720 => "720P".into(),
        x => format!("{x}P"),
    }
}
