//! The folder browser: breadcrumbs, subfolders and the videos in a folder.

use super::*;

impl LibraryView {
    pub(super) fn folder_browser(&mut self, ui: &mut egui::Ui, p: &egui::Painter, content: Rect) -> Action {
        let header = Rect::from_min_size(content.min + vec2(24.0, 12.0), vec2(content.width() - 48.0, 30.0));
        let cy = header.center().y;

        // Breadcrumb: All folders / root / a / b
        let mut crumbs: Vec<(String, Option<FolderLoc>)> = vec![(tr("All folders").into(), None)];
        if let Some(loc) = &self.folder_loc
            && let Some(root) = self.folders.iter().find(|f| f.id == loc.root) {
                crumbs.push((base_name(&root.path), Some(FolderLoc { root: loc.root, parts: Vec::new() })));
                for i in 0..loc.parts.len() {
                    crumbs.push((loc.parts[i].clone(), Some(FolderLoc { root: loc.root, parts: loc.parts[..=i].to_vec() })));
                }
            }
        let mut x = header.left();
        // "Up" arrow.
        if self.folder_loc.is_some() {
            let up = Rect::from_center_size(pos2(x + 12.0, cy), vec2(24.0, 24.0));
            let ur = ui.interact(up, ui.scope_id().with("folder_up"), Sense::click());
            let c = if ur.hovered() { ACCENT } else { theme::text_2() };
            let st = Stroke::new(1.6, c);
            p.line_segment([pos2(up.center().x, cy + 6.0), pos2(up.center().x, cy - 6.0)], st);
            p.line_segment([pos2(up.center().x - 5.0, cy - 1.0), pos2(up.center().x, cy - 6.0)], st);
            p.line_segment([pos2(up.center().x + 5.0, cy - 1.0), pos2(up.center().x, cy - 6.0)], st);
            if ur.clicked() {
                self.folder_loc = match self.folder_loc.take() {
                    Some(mut l) if !l.parts.is_empty() => {
                        l.parts.pop();
                        Some(l)
                    }
                    _ => None,
                };
            }
            x += 32.0;
        }
        let n = crumbs.len();
        let mut goto = None;
        for (i, (name, loc)) in crumbs.into_iter().enumerate() {
            let last = i + 1 == n;
            let g = p.layout_no_wrap(name, FontId::proportional(13.0), theme::text());
            let r = Rect::from_min_size(pos2(x, cy - g.size().y / 2.0), g.size());
            let resp = ui.interact(r.expand(3.0), ui.scope_id().with(("crumb", i)), Sense::click());
            let c = if last { theme::text() } else if resp.hovered() { ACCENT } else { theme::text_2() };
            p.galley(r.min, g, c);
            if resp.clicked() && !last {
                goto = Some(loc);
            }
            x = r.right() + 8.0;
            if !last {
                p.text(pos2(x, cy), Align2::LEFT_CENTER, "/", FontId::proportional(13.0), theme::text_3());
                x += 14.0;
            }
        }
        if let Some(loc) = goto {
            self.folder_loc = loc;
        }

        // Cells: sub-folders first, then videos directly in this folder.
        let (cells, play_all) = self.folder_list();
        let video_n = cells.iter().filter(|c| matches!(c, Cell::Video(_))).count();
        let folder_n = cells.len() - video_n;
        let stat = tf("{} folders · {} videos", &[&folder_n, &video_n]);
        let (pa_left, pa_clicked) = text_btn(ui, p, pos2(header.right(), cy), "play_all", tr("Play all"), ACCENT);
        p.text(pos2(pa_left - 20.0, cy), Align2::RIGHT_CENTER, stat, FontId::monospace(11.0), theme::text_3());

        let grid_rect = Rect::from_min_max(pos2(content.left() + 24.0, header.bottom() + 8.0), pos2(content.right() - 12.0, content.bottom()));
        if cells.is_empty() {
            p.text(grid_rect.center() - vec2(0.0, 40.0), Align2::CENTER_CENTER, tr("No videos in this folder"), FontId::proportional(14.0), theme::text_2());
            return Action::None;
        }
        let action = self.grid(ui, grid_rect, &cells, false, "folder_grid");
        if pa_clicked && !play_all.is_empty() {
            return Action::PlayAll((*play_all).clone());
        }
        action
    }

    /// Cells for the current folder location, plus every video below it
    /// (recursive, natural order) for "Play all".
    pub(super) fn folder_list(&mut self) -> (Rc<Vec<Cell>>, Rc<Vec<String>>) {
        if let Some((revision, loc, cells, play_all)) = &self.cached.folder
            && *revision == self.revision && *loc == self.folder_loc {
                return (cells.clone(), play_all.clone());
            }
        let (cells, play_all) = self.folder_cells();
        let (cells, play_all) = (Rc::new(cells), Rc::new(play_all));
        self.cached.folder = Some((self.revision, self.folder_loc.clone(), cells.clone(), play_all.clone()));
        self.cached.folder_stats.clear();
        (cells, play_all)
    }

    pub(super) fn folder_cells(&self) -> (Vec<Cell>, Vec<String>) {
        let Some(loc) = &self.folder_loc else {
            // Top level: one card per watched root.
            let mut all = Vec::new();
            let cells = self
                .folders
                .iter()
                .map(|f| {
                    all.extend(self.videos_under(&FolderLoc { root: f.id, parts: Vec::new() }));
                    Cell::Folder { name: base_name(&f.path), loc: FolderLoc { root: f.id, parts: Vec::new() } }
                })
                .collect();
            return (cells, all);
        };
        let Some(dir) = self.loc_path(loc) else { return (Vec::new(), Vec::new()) };
        let mut subs: BTreeMap<String, ()> = BTreeMap::new();
        let mut here: Vec<&Video> = Vec::new();
        for v in self.videos.iter().filter(|v| v.folder_id == loc.root) {
            let Ok(rel) = Path::new(&v.path).strip_prefix(&dir) else { continue };
            let comps: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            match comps.len() {
                0 => {}
                1 => here.push(v),
                _ => {
                    subs.insert(comps[0].clone(), ());
                }
            }
        }
        let mut sub_names: Vec<String> = subs.into_keys().collect();
        sub_names.sort_by(|a, b| natural_cmp(a, b));
        here.sort_by(|a, b| natural_cmp(&a.title, &b.title));
        let mut cells: Vec<Cell> = sub_names
            .into_iter()
            .map(|name| {
                let mut parts = loc.parts.clone();
                parts.push(name.clone());
                Cell::Folder { name, loc: FolderLoc { root: loc.root, parts } }
            })
            .collect();
        cells.extend(here.iter().map(|v| Cell::Video(v.id)));
        (cells, self.videos_under(loc))
    }

    pub(super) fn loc_path(&self, loc: &FolderLoc) -> Option<PathBuf> {
        let root = self.folders.iter().find(|f| f.id == loc.root)?;
        let mut p = PathBuf::from(&root.path);
        for part in &loc.parts {
            p.push(part);
        }
        Some(p)
    }

    /// Paths of all videos under `loc`, recursively, in natural path order.
    pub(super) fn videos_under(&self, loc: &FolderLoc) -> Vec<String> {
        let Some(dir) = self.loc_path(loc) else { return Vec::new() };
        let mut v: Vec<(String, String)> = self
            .videos
            .iter()
            .filter(|v| v.folder_id == loc.root)
            .filter_map(|v| {
                let rel = Path::new(&v.path).strip_prefix(&dir).ok()?;
                Some((rel.to_string_lossy().into_owned(), v.path.clone()))
            })
            .collect();
        v.sort_by(|a, b| natural_cmp(&a.0, &b.0));
        v.into_iter().map(|(_, p)| p).collect()
    }

    pub(super) fn folder_stats(&self, loc: &FolderLoc) -> FolderStats {
        let Some(dir) = self.loc_path(loc) else { return (Vec::new(), 0, 0.0, 0) };
        let mut inside: Vec<&Video> = self
            .videos
            .iter()
            .filter(|v| v.folder_id == loc.root && Path::new(&v.path).starts_with(&dir))
            .collect();
        inside.sort_by(|a, b| natural_cmp(&a.path, &b.path));
        let total: f64 = inside.iter().map(|v| v.duration).sum();
        let finished = |v: &&&Video| !self.hide_history && v.progress().is_some_and(|p| p >= FINISHED);
        let watched = inside.iter().filter(finished).count();
        let covers = inside.iter().take(4).map(|v| v.id).collect();
        (covers, inside.len(), total, watched)
    }
}
