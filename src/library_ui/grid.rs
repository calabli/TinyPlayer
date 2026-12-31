//! The thumbnail grid of videos, its filtering, and the empty library page.

use super::*;

pub(super) fn matches_search(v: &Video, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let hay = format!("{} {} {}", v.title, v.tags.join(" "), v.path).to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// What a library with no folders shows: how to start one.
pub(super) fn empty_library(ui: &mut egui::Ui, p: &egui::Painter, content: Rect) -> Action {
    let c = content.center() - vec2(0.0, 30.0);
    let card = Rect::from_center_size(c - vec2(0.0, 10.0), vec2(420.0f32.min(content.width() - 40.0), 192.0));
    p.rect_filled(card, 18.0, theme::panel());
    p.rect_stroke(card, 18.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
    icons::draw(p, Icon::Folder, pos2(card.center().x, card.top() + 44.0), 26.0, ACCENT);
    p.text(pos2(card.center().x, card.top() + 84.0), Align2::CENTER_CENTER, tr("Build your library"), FontId::proportional(15.0), theme::text());
    p.text(
        pos2(card.center().x, card.top() + 108.0),
        Align2::CENTER_CENTER,
        tr("Add folders of videos for automatic thumbnails, tags and search"),
        FontId::proportional(12.0),
        theme::text_2(),
    );
    let mut action = Action::None;
    let y = card.top() + 148.0;
    if text_btn(ui, p, pos2(card.center().x - 14.0, y), "empty_add", tr("+ Add folder"), ACCENT).1 {
        action = Action::AddFolder;
    }
    let open_w = p.layout_no_wrap(tr("Open file").into(), FontId::proportional(13.0), theme::text()).size().x;
    if text_btn(ui, p, pos2(card.center().x + 14.0 + open_w, y), "empty_open", tr("Open file"), theme::text_2()).1 {
        action = Action::OpenFile;
    }
    p.text(pos2(c.x, card.bottom() + 24.0), Align2::CENTER_CENTER, tr("Or just drop a video into this window"), FontId::proportional(11.0), theme::text_3());
    action
}

impl LibraryView {
    pub(super) fn grid_view(&mut self, ui: &mut egui::Ui, p: &egui::Painter, content: Rect) -> Action {
        let (cells, total) = self.grid_cells();
        let header = Rect::from_min_size(content.min + vec2(24.0, 12.0), vec2(content.width() - 48.0, 30.0));
        let mut hx = header.left();

        // Title for collection/most-played views.
        let title = match self.view {
            View::Favorites(Some(c)) => self.collections.iter().find(|x| x.id == c).map(|x| crate::library::collection_label(&x.name).to_string()),
            View::Favorites(None) => Some(tr("All favorites").to_string()),
            View::MostPlayed => Some(tr("Most played").to_string()),
            View::Removed => Some(tr("Removed from the library").to_string()),
            _ => None,
        };
        if let Some(t) = title {
            let g = p.layout_no_wrap(t, FontId::proportional(15.0), theme::text());
            let w = g.size().x;
            p.galley(pos2(hx, header.center().y - g.size().y / 2.0), g, theme::text());
            hx += w + 12.0;
        }
        let mut remove_tag_filter = None;
        for t in &self.tags_sel {
            let g = p.layout_no_wrap(format!("# {t}  ×"), FontId::proportional(12.0), Color32::WHITE);
            let r = Rect::from_min_size(pos2(hx, header.center().y - 11.0), g.size() + vec2(16.0, 6.0));
            let resp = ui.interact(r, ui.scope_id().with(("tagf", t.as_str())), Sense::click());
            p.rect_filled(r, 11.0, if resp.hovered() { ACCENT.gamma_multiply(0.8) } else { ACCENT });
            p.galley(r.min + vec2(8.0, 3.0), g, Color32::WHITE);
            if resp.clicked() {
                remove_tag_filter = Some(t.clone());
            }
            hx = r.right() + 8.0;
        }
        p.text(
            pos2(hx, header.center().y),
            Align2::LEFT_CENTER,
            tf("{} videos · {}", &[&cells.len(), &fmt_time(total)]),
            FontId::monospace(11.0),
            theme::text_3(),
        );
        if !matches!(self.view, View::Continue | View::MostPlayed) {
            let mut sx = header.right();
            for (sort, label) in [
                (Sort::Duration, tr("Duration")),
                (Sort::Name, tr("Name")),
                (Sort::Plays, tr("Plays")),
                (Sort::Played, tr("Recently played")),
                (Sort::Added, tr("Recently added")),
            ] {
                if self.hide_history && matches!(sort, Sort::Plays | Sort::Played) {
                    continue;
                }
                let g = p.layout_no_wrap(label.into(), FontId::proportional(12.0), theme::text());
                let r = Rect::from_min_size(pos2(sx - g.size().x - 12.0, header.center().y - 12.0), vec2(g.size().x + 12.0, 24.0));
                let resp = ui.interact(r, ui.scope_id().with(("sort", label)), Sense::click());
                let on = self.sort == sort;
                let c = if on { ACCENT } else if resp.hovered() { theme::text() } else { theme::text_2() };
                p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.0), c);
                if resp.clicked() {
                    self.sort = sort;
                }
                sx = r.left() - 4.0;
            }
        }
        if let Some(t) = remove_tag_filter {
            self.tags_sel.retain(|x| x != &t);
        }

        let grid_rect = Rect::from_min_max(pos2(content.left() + 24.0, header.bottom() + 8.0), pos2(content.right() - 12.0, content.bottom()));
        if cells.is_empty() {
            let msg = match self.view {
                View::Favorites(_) => tr("No favorites yet. Hover a video and click its star"),
                View::MostPlayed => tr("Nothing played yet"),
                View::Continue => tr("No videos in progress"),
                _ => tr("No matching videos"),
            };
            p.text(grid_rect.center() - vec2(0.0, 40.0), Align2::CENTER_CENTER, msg, FontId::proportional(14.0), theme::text_2());
            return Action::None;
        }
        let ranked = self.view == View::MostPlayed;
        self.grid(ui, grid_rect, &cells, ranked, "library_grid")
    }

    /// The grid's cells and their total length.
    pub(super) fn grid_cells(&mut self) -> (Rc<Vec<Cell>>, f64) {
        let key = GridKey {
            revision: self.revision,
            view: self.view,
            sort: self.sort,
            search: self.search.clone(),
            tags: self.tags_sel.clone(),
            folder: self.folder_sel,
        };
        if let Some((cached, cells, total)) = &self.cached.grid
            && *cached == key {
                return (cells.clone(), *total);
            }
        let videos = self.filtered();
        let total = videos.iter().map(|v| v.duration).sum();
        let cells: Rc<Vec<Cell>> = Rc::new(videos.iter().map(|v| Cell::Video(v.id)).collect());
        self.cached.grid = Some((key, cells.clone(), total));
        (cells, total)
    }

    pub(super) fn filtered(&self) -> Vec<&Video> {
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(str::to_string).collect();
        let week_ago = crate::history::now_secs() - 7 * 24 * 3600;
        let shown = if self.view == View::Removed { &self.hidden } else { &self.videos };
        let mut out: Vec<&Video> = shown
            .iter()
            .filter(|v| match self.view {
                View::All | View::Removed => true,
                View::Continue => v.progress().is_some_and(|p| p < FINISHED),
                View::Recent => v.added_at >= week_ago,
                View::MostPlayed => v.plays > 0,
                View::Favorites(None) => !v.collections.is_empty(),
                View::Favorites(Some(c)) => v.collections.contains(&c),
            })
            .filter(|v| self.folder_sel.is_none_or(|f| v.folder_id == f))
            .filter(|v| self.tags_sel.iter().all(|t| v.tags.iter().any(|vt| vt.eq_ignore_ascii_case(t))))
            .filter(|v| matches_search(v, &words))
            .collect();
        let sort = match self.view {
            View::Continue => Sort::Played,
            View::MostPlayed => Sort::Plays,
            _ => self.sort,
        };
        match sort {
            Sort::Played => out.sort_by(|a, b| b.last_played.cmp(&a.last_played).then(b.added_at.cmp(&a.added_at))),
            Sort::Added => out.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(b.id.cmp(&a.id))),
            Sort::Name => out.sort_by(|a, b| natural_cmp(&a.title, &b.title)),
            Sort::Duration => out.sort_by(|a, b| b.duration.total_cmp(&a.duration)),
            Sort::Plays => out.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.last_played.cmp(&a.last_played))),
        }
        out
    }

    pub(super) fn grid(&mut self, ui: &mut egui::Ui, rect: Rect, cells: &[Cell], ranked: bool, salt: &str) -> Action {
        let mut action = Action::None;
        let width = rect.width() - 12.0;
        let cols = (((width + GAP) / (CARD_MIN_W + GAP)).floor() as usize).max(1);
        let card_w = (width - GAP * (cols as f32 - 1.0)) / cols as f32;
        let thumb_h = card_w * 9.0 / 16.0;
        let card_h = thumb_h + META_H;
        let rows = cells.len().div_ceil(cols);
        let total_h = rows as f32 * (card_h + GAP);
        let mut events: Vec<CardEvent> = Vec::new();

        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).show_viewport(ui, |ui, vp| {
                ui.set_min_size(vec2(width, total_h));
                let origin = ui.max_rect().min;
                let first = ((vp.top() / (card_h + GAP)).floor().max(0.0)) as usize;
                let last = (((vp.bottom() / (card_h + GAP)).ceil()) as usize).min(rows);
                let p = ui.painter().clone();
                for row in first..last {
                    for col in 0..cols {
                        let i = row * cols + col;
                        let Some(cell) = cells.get(i) else { break };
                        let pos = origin + vec2(col as f32 * (card_w + GAP), row as f32 * (card_h + GAP));
                        let card = Rect::from_min_size(pos, vec2(card_w, card_h));
                        let thumb = Rect::from_min_size(pos, vec2(card_w, thumb_h));
                        match cell {
                            Cell::Video(id) => {
                                let id = *id;
                                self.ensure_thumb(ui.ctx(), id);
                                let tex = self.use_thumb(id);
                                let Some(v) = self.video(id) else { continue };
                                let rank = ranked.then_some(i + 1);
                                // In the favorites, a video favorited from the player starts where it was.
                                let mark = matches!(self.view, View::Favorites(_)).then_some(v.favorite_at).flatten();
                                if let Some(ev) = draw_card(ui, &p, card, thumb, v, tex, rank, mark, self.hide_history) {
                                    events.push(ev);
                                }
                            }
                            Cell::Folder { name, loc } => {
                                let stats = match self.cached.folder_stats.get(loc) {
                                    Some(stats) => stats.clone(),
                                    None => {
                                        let stats = self.folder_stats(loc);
                                        self.cached.folder_stats.insert(loc.clone(), stats.clone());
                                        stats
                                    }
                                };
                                let (covers, count, total, watched) = stats;
                                for &id in &covers {
                                    self.ensure_thumb(ui.ctx(), id);
                                }
                                let texs: Vec<Option<egui::TextureId>> =
                                    covers.iter().map(|id| self.use_thumb(*id)).collect();
                                if let Some(ev) = draw_folder_card(ui, &p, card, thumb, name, loc, &texs, count, total, watched) {
                                    events.push(ev);
                                }
                            }
                        }
                    }
                }
            });
        });
        self.evict_thumbs();

        for ev in events {
            match ev {
                CardEvent::Play(path) => action = Action::Play(path),
                CardEvent::PlayAt(path, at) => action = Action::PlayAt(path, at),
                CardEvent::OpenFolder(loc) => {
                    self.folder_loc = Some(loc);
                }
                CardEvent::PlayFolder(loc) => {
                    let paths = self.videos_under(&loc);
                    if !paths.is_empty() {
                        action = Action::PlayAll(paths);
                    }
                }
                CardEvent::CheckFolder(loc) => {
                    if let Some(path) = self.loc_path(&loc) {
                        self.check_duplicates(path);
                    }
                }
                CardEvent::TagFilter(t) => {
                    toggle_tag(&mut self.tags_sel, &t);
                    self.mode = Mode::Grid;
                }
                CardEvent::EditTags(id, at) => {
                    self.popups.tag_edit = Some((id, String::new(), false));
                    self.popups.tag_edit_pos = at;
                }
                CardEvent::RemoveTag(id, t) => {
                    if let Some(lib) = &self.lib {
                        lib.remove_tag(id, &t);
                    }
                    self.dirty = true;
                }
                CardEvent::Favorite(id, at) => {
                    self.popups.fav_picker = Some((id, at));
                    self.popups.fav_picker_fresh = true;
                }
                CardEvent::Reveal(path) => reveal_in_file_manager(&path),
                CardEvent::SetHidden(id, hidden) => {
                    if let Some(lib) = &self.lib {
                        lib.set_hidden(id, hidden);
                    }
                    self.dirty = true;
                }
            }
        }
        action
    }
}
