//! The left navigation: views, collections, tags and folders.

use super::*;

pub(crate) fn nav_item(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    r: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    count: Option<usize>,
    on: bool,
) -> bool {
    nav_item_indented(ui, p, r, id, label, count, on, 0.0)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn nav_item_indented(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    r: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    count: Option<usize>,
    on: bool,
    indent: f32,
) -> bool {
    let pill = Rect::from_min_max(pos2(r.left() + 8.0, r.top() + 1.0), pos2(r.right() - 8.0, r.bottom() - 1.0));
    let resp = ui.interact(pill, ui.scope_id().with(id), Sense::click());
    if on {
        let active_bg = if theme::is_light() { Color32::from_black_alpha(18) } else { Color32::from_white_alpha(26) };
        p.rect_filled(pill, 8.0, active_bg);
    } else if resp.hovered() {
        p.rect_filled(pill, 8.0, theme::tint(10));
    }
    let text = elide(p, label, FontId::proportional(13.0), r.width() - 70.0 - indent);
    p.text(pos2(r.left() + 18.0 + indent, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(13.0), if on || resp.hovered() { theme::text() } else { theme::text_2() });
    if let Some(n) = count {
        p.text(pos2(r.right() - 16.0, r.center().y), Align2::RIGHT_CENTER, n.to_string(), FontId::monospace(10.0), theme::text_3());
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

impl LibraryView {
    pub(super) fn nav(&mut self, ui: &mut egui::Ui, p: &egui::Painter, nav: Rect) {
        p.rect_filled(nav, 0.0, theme::panel());
        p.line_segment([nav.right_top(), nav.right_bottom()], Stroke::new(0.5, theme::line()));
        scrolled(ui, nav, "library_nav", |ui, nav| self.nav_items(ui, nav));
    }

    /// Everything in the nav, from the top of `nav`. Returns the y after it.
    fn nav_items(&mut self, ui: &mut egui::Ui, nav: Rect) -> f32 {
        let np = ui.painter().clone();
        let mut y = nav.top() + 12.0;
        let grid_mode = self.mode == Mode::Grid;
        self.refresh_nav_counts();
        let Some((_, [continue_n, recent_n, played_n], tag_counts)) = &self.cached.nav else { return y };
        let ([continue_n, recent_n, played_n], tag_counts) = ([*continue_n, *recent_n, *played_n], tag_counts.clone());
        for (view, label, n) in [
            (View::All, tr("All"), self.videos.len()),
            (View::Continue, tr("Continue watching"), continue_n),
            (View::Recent, tr("Recently added"), recent_n),
            (View::MostPlayed, tr("Most played"), played_n),
            (View::Removed, tr("Removed"), self.hidden.len()),
        ] {
            if self.hide_history && matches!(view, View::Continue | View::MostPlayed) || view == View::Removed && n == 0 {
                continue;
            }
            let r = Rect::from_min_size(pos2(nav.left(), y), vec2(NAV_W, 30.0));
            if nav_item(ui, &np, r, ("nav", label), label, Some(n), grid_mode && self.view == view) {
                self.view = view;
                self.mode = Mode::Grid;
            }
            y += 30.0;
        }

        y = self.nav_collections(ui, &np, nav, y, grid_mode);
        if !tag_counts.is_empty() {
            y = self.nav_tags(ui, &np, nav, y, &tag_counts);
        }
        self.nav_folders(ui, &np, nav, y) + 12.0
    }

    /// Favorites and collections, and the field for a new one. Returns the y after them.
    fn nav_collections(&mut self, ui: &mut egui::Ui, np: &egui::Painter, nav: Rect, mut y: f32, grid_mode: bool) -> f32 {
        y += 12.0;
        np.text(pos2(nav.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, "COLLECTIONS", FontId::monospace(10.0), theme::text_3());
        let plus = Rect::from_center_size(pos2(nav.right() - 20.0, y + 8.0), vec2(22.0, 22.0));
        let pr = ui.interact(plus, ui.scope_id().with("new_collection"), Sense::click());
        np.text(plus.center(), Align2::CENTER_CENTER, "+", FontId::proportional(15.0), if pr.hovered() { ACCENT } else { theme::text_3() });
        if pr.clicked() {
            self.new_collection = Some(String::new());
        }
        y += 22.0;
        let fav_n = self.videos.iter().filter(|v| !v.collections.is_empty()).count();
        let r = Rect::from_min_size(pos2(nav.left(), y), vec2(NAV_W, 28.0));
        if nav_item(ui, np, r, "fav_all", tr("All favorites"), Some(fav_n), grid_mode && self.view == View::Favorites(None)) {
            self.view = View::Favorites(None);
            self.mode = Mode::Grid;
        }
        y += 28.0;
        let mut delete = None;
        for c in &self.collections {
            let r = Rect::from_min_size(pos2(nav.left(), y), vec2(NAV_W, 28.0));
            let on = grid_mode && self.view == View::Favorites(Some(c.id));
            if nav_item_indented(ui, np, r, ("coll", c.id), crate::library::collection_label(&c.name), Some(c.count as usize), on, 20.0) {
                self.view = View::Favorites(Some(c.id));
                self.mode = Mode::Grid;
            }
            icons::draw(np, Icon::Star, pos2(r.left() + 24.0, r.center().y), 11.0, if on { ACCENT } else { theme::text_3() });
            ui.interact(r, ui.scope_id().with(("coll", c.id)), Sense::click()).context_menu(|ui| {
                if ui.button(tr("Delete collection (keeps the videos)")).clicked() {
                    delete = Some(c.id);
                    ui.close();
                }
            });
            y += 28.0;
        }
        if let (Some(id), Some(lib)) = (delete, &self.lib) {
            lib.delete_collection(id);
            self.dirty = true;
        }
        if self.new_collection.is_some() {
            y = self.new_collection_field(ui, np, nav, y);
        }
        y
    }

    /// The inline field for naming a new collection. Returns the y after it.
    fn new_collection_field(&mut self, ui: &mut egui::Ui, np: &egui::Painter, nav: Rect, y: f32) -> f32 {
        let Some(name) = &mut self.new_collection else { return y };
        let r = Rect::from_min_size(pos2(nav.left() + 14.0, y + 2.0), vec2(NAV_W - 28.0, 24.0));
        np.rect_stroke(r, 4.0, Stroke::new(0.5, ACCENT), StrokeKind::Inside);
        let mut done = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(r.shrink2(vec2(8.0, 3.0))), |ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text(tr("Collection name"))
                    .frame(egui::Frame::NONE)
                    .text_color(theme::text())
                    .font(FontId::proportional(12.0)),
            );
            if !resp.has_focus() && !resp.lost_focus() {
                resp.request_focus();
            }
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter)) {
                done = Some(true);
            } else if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) || (resp.lost_focus() && !resp.has_focus()) {
                done = Some(false);
            }
        });
        match done {
            Some(true) => {
                if let Some(lib) = &self.lib {
                    lib.create_collection(name);
                }
                self.new_collection = None;
                self.dirty = true;
            }
            Some(false) => self.new_collection = None,
            None => {}
        }
        y + 30.0
    }

    /// The most used tags. Returns the y after them.
    fn nav_tags(&mut self, ui: &mut egui::Ui, np: &egui::Painter, nav: Rect, mut y: f32, tag_counts: &[(String, usize)]) -> f32 {
        y += 12.0;
        np.text(pos2(nav.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, "TAGS", FontId::monospace(10.0), theme::text_3());
        y += 22.0;
        for (tag, n) in tag_counts.iter().take(10) {
            let r = Rect::from_min_size(pos2(nav.left(), y), vec2(NAV_W, 28.0));
            let on = self.tags_sel.iter().any(|t| t.eq_ignore_ascii_case(tag));
            if nav_item(ui, np, r, ("tag", tag.as_str()), &format!("# {tag}"), Some(*n), on) {
                toggle_tag(&mut self.tags_sel, tag);
                self.mode = Mode::Grid;
            }
            y += 28.0;
        }
        y
    }

    /// Watched folders: filter or browse, check for duplicates, or remove.
    /// Returns the y after them.
    fn nav_folders(&mut self, ui: &mut egui::Ui, np: &egui::Painter, nav: Rect, mut y: f32) -> f32 {
        y += 12.0;
        np.text(pos2(nav.left() + 18.0, y + 8.0), Align2::LEFT_CENTER, "FOLDERS", FontId::monospace(10.0), theme::text_3());
        y += 22.0;
        let mut remove_folder = None;
        let mut check_folder = None;
        for f in &self.folders {
            let r = Rect::from_min_size(pos2(nav.left(), y), vec2(NAV_W, 28.0));
            let name = base_name(&f.path);
            let on = if self.mode == Mode::Folders {
                self.folder_loc.as_ref().is_some_and(|l| l.root == f.id)
            } else {
                self.folder_sel == Some(f.id)
            };
            let hovered = ui.rect_contains_pointer(r);
            if nav_item(ui, np, r, ("folder", f.id), &name, if hovered { None } else { Some(f.count as usize) }, on) {
                if self.mode == Mode::Folders {
                    self.folder_loc = Some(FolderLoc { root: f.id, parts: Vec::new() });
                } else {
                    self.folder_sel = if on { None } else { Some(f.id) };
                }
            }
            ui.interact(r, ui.scope_id().with(("folder", f.id)), Sense::click()).context_menu(|ui| {
                if ui.button(tr("Check this folder for duplicates")).clicked() {
                    check_folder = Some(PathBuf::from(&f.path));
                    ui.close();
                }
            });
            if hovered {
                let x = Rect::from_center_size(pos2(r.right() - 18.0, r.center().y), vec2(22.0, 22.0));
                let xr = ui.interact(x, ui.scope_id().with(("folder_rm", f.id)), Sense::click());
                icons::draw(np, Icon::Close, x.center(), 11.0, if xr.hovered() { ACCENT } else { theme::text_3() });
                let clicked = xr.clicked();
                xr.on_hover_text(format!("{}\n{}", tr("Remove from library (keeps the file)"), f.path));
                if clicked {
                    remove_folder = Some(f.id);
                }
            }
            y += 28.0;
        }
        if let Some(id) = remove_folder {
            self.ask_to_remove_folder(id);
        }
        if let Some(path) = check_folder {
            self.check_duplicates(path);
        }
        y
    }

    pub(super) fn refresh_nav_counts(&mut self) {
        if self.cached.nav.as_ref().is_some_and(|(revision, ..)| *revision == self.revision) {
            return;
        }
        let continue_n = self.videos.iter().filter(|v| v.progress().is_some_and(|x| x < FINISHED)).count();
        let week_ago = crate::history::now_secs() - 7 * 24 * 3600;
        let recent_n = self.videos.iter().filter(|v| v.added_at >= week_ago).count();
        let played_n = self.videos.iter().filter(|v| v.plays > 0).count();
        let mut tags: HashMap<String, (String, usize)> = HashMap::new();
        for t in self.videos.iter().flat_map(|v| &v.tags) {
            tags.entry(t.to_lowercase()).or_insert_with(|| (t.clone(), 0)).1 += 1;
        }
        let mut tag_counts: Vec<(String, usize)> = tags.into_values().collect();
        tag_counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| natural_cmp(&a.0, &b.0)));
        self.cached.nav = Some((self.revision, [continue_n, recent_n, played_n], tag_counts));
    }

    /// Opens the manage page's duplicate check for one folder.
    pub(super) fn check_duplicates(&mut self, path: PathBuf) {
        self.mode = Mode::Manage;
        self.manager.check_library_folder(path);
    }
}
