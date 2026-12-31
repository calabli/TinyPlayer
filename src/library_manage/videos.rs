//! The Videos page: folders and videos as rows, sorting, selection and the batch bar.

use super::*;

pub(super) fn column(r: Rect, right: f32, width: f32) -> Rect {
    Rect::from_min_max(pos2(right - width, r.top()), pos2(right, r.bottom()))
}

pub(super) fn format_size(bytes: i64) -> String {
    const GB: f64 = 1e9;
    const MB: f64 = 1e6;
    let b = bytes as f64;
    if b >= GB { format!("{:.1} GB", b / GB) } else { format!("{:.0} MB", b / MB) }
}

/// A file time as a date, in UTC.
pub(super) fn format_date(secs: i64) -> String {
    if secs <= 0 {
        return "—".to_string();
    }
    // Howard Hinnant's days-to-civil algorithm.
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

pub(super) fn draw_folder_icon(p: &egui::Painter, r: Rect) {
    let color = Color32::from_rgb(0x8F, 0xC0, 0xF8);
    let body = Rect::from_min_max(r.min + vec2(3.0, 4.0), r.max - vec2(3.0, 2.0));
    let tab = Rect::from_min_size(r.min + vec2(3.0, 1.0), vec2(8.0, 4.0));
    p.rect_filled(tab, 1.0, color);
    p.rect_filled(body, 2.0, color);
}

pub(super) fn draw_check(p: &egui::Painter, c: egui::Pos2, on: bool, hovered: bool) {
    let r = Rect::from_center_size(c, vec2(15.0, 15.0));
    if on {
        p.rect_filled(r, 3.0, ACCENT);
        let points = [c + vec2(-3.5, 0.0), c + vec2(-1.0, 3.0), c + vec2(4.0, -3.0)];
        p.line_segment([points[0], points[1]], Stroke::new(1.6, Color32::WHITE));
        p.line_segment([points[1], points[2]], Stroke::new(1.6, Color32::WHITE));
    } else {
        p.rect_stroke(r, 3.0, Stroke::new(1.0, if hovered { ACCENT } else { theme::text_3() }), StrokeKind::Inside);
    }
}

impl Manager {
    /// Building the rows walks every video's path, so it isn't done per frame.
    pub(super) fn cached_rows(&mut self, d: &Data) -> Rc<Vec<Row>> {
        let key = RowsKey {
            revision: d.revision,
            set: self.set,
            cwd: self.cwd.clone(),
            search: d.search.to_string(),
            col: self.col,
            descending: self.descending,
            offline: self.disks.offline.clone(),
        };
        if let Some((cached, rows)) = &self.rows
            && *cached == key {
                return rows.clone();
            }
        let rows = Rc::new(self.rows(d));
        self.rows = Some((key, rows.clone()));
        rows
    }

    pub(super) fn rows(&self, d: &Data) -> Vec<Row> {
        let roots = self.root_ids(d.folders);
        let folder_path: HashMap<i64, &str> = d.folders.iter().map(|f| (f.id, f.path.as_str())).collect();
        let scoped: Vec<&Video> = d.videos.iter().filter(|v| roots.contains(&v.folder_id)).collect();

        let mut dirs: BTreeMap<PathBuf, Stats> = BTreeMap::new();
        for v in &scoped {
            let Some(root) = folder_path.get(&v.folder_id).map(Path::new) else { continue };
            for dir in Path::new(&v.path).ancestors().skip(1) {
                let entry = dirs.entry(dir.to_path_buf()).or_default();
                entry.count += 1;
                entry.duration += v.duration;
                entry.size += v.size;
                entry.mtime = entry.mtime.max(v.mtime);
                if dir == root {
                    break;
                }
            }
        }

        let words: Vec<String> = d.search.to_lowercase().split_whitespace().map(str::to_string).collect();
        let mut rows = Vec::new();
        if !words.is_empty() {
            let hits: Vec<Row> = dirs
                .iter()
                .filter(|(path, _)| {
                    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                    words.iter().all(|w| name.contains(w.as_str()))
                })
                .map(|(path, stats)| Row::Folder {
                    path: path.clone(),
                    stats: *stats,
                    parent: path.parent().map(|x| x.to_string_lossy().into_owned()),
                    offline: false,
                    root: d.folders.iter().any(|f| Path::new(&f.path) == path),
                })
                .collect();
            if !hits.is_empty() {
                rows.push(Row::Header(tr("Folders").to_string()));
                rows.extend(hits);
            }
            let mut videos: Vec<&&Video> = scoped
                .iter()
                .filter(|v| {
                    let tags = v.tags.join(" ");
                    let text = format!("{} {} {tags}", v.title, v.path).to_lowercase();
                    words.iter().all(|w| text.contains(w.as_str()))
                })
                .collect();
            self.sort(&mut videos);
            if !videos.is_empty() {
                rows.push(Row::Header(tr("Videos").to_string()));
                rows.extend(videos.iter().map(|v| Row::Video { id: v.id, with_path: true }));
            }
        } else if let Some(cwd) = &self.cwd {
            for (path, stats) in &dirs {
                if path.parent() == Some(cwd.as_path()) {
                    rows.push(Row::Folder { path: path.clone(), stats: *stats, parent: None, offline: false, root: false });
                }
            }
            let mut videos: Vec<&&Video> = scoped.iter().filter(|v| Path::new(&v.path).parent() == Some(cwd.as_path())).collect();
            self.sort(&mut videos);
            rows.extend(videos.iter().map(|v| Row::Video { id: v.id, with_path: false }));
        } else {
            for id in &roots {
                if let Some(path) = folder_path.get(id) {
                    let path = PathBuf::from(path);
                    let offline = self.disks.offline.contains(id);
                    let mut stats = dirs.get(&path).copied().unwrap_or_default();
                    if offline {
                        stats.count = d.folders.iter().find(|f| f.id == *id).map_or(0, |f| f.missing as usize);
                    }
                    let parent = path.parent().map(|x| x.to_string_lossy().into_owned());
                    rows.push(Row::Folder { path, stats, parent, offline, root: true });
                }
            }
        }
        rows
    }

    pub(super) fn sort(&self, videos: &mut [&&Video]) {
        videos.sort_by(|a, b| {
            let order = match self.col {
                Col::Name => natural_cmp(&a.title, &b.title),
                Col::Duration => a.duration.total_cmp(&b.duration),
                Col::Size => a.size.cmp(&b.size),
                Col::Date => a.mtime.cmp(&b.mtime),
            };
            if self.descending { order.reverse() } else { order }
        });
    }

    pub(super) fn videos_page(&mut self, ui: &mut egui::Ui, p: &egui::Painter, rect: Rect, d: &Data, out: &mut Outcome) {
        let rect = rect.shrink2(vec2(16.0, 0.0));
        let searching = !d.search.trim().is_empty();
        let rows = self.cached_rows(d);
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        if searching {
            let folders = rows.iter().filter(|r| matches!(r, Row::Folder { .. })).count();
            let videos = rows.iter().filter(|r| matches!(r, Row::Video { .. })).count();
            let text = tf("\"{}\": {} folders, {} videos", &[&d.search.trim(), &folders, &videos]);
            p.text(pos2(head.left(), head.center().y), Align2::LEFT_CENTER, text, FontId::proportional(13.0), theme::text_2());
        } else {
            self.breadcrumb(ui, p, head, d);
            if let Some(cwd) = self.cwd.clone() {
                let mut x = head.right();
                if button(ui, p, &mut x, head.center().y, "check_here", tr("Check this folder for duplicates"), false) {
                    self.check_folder(cwd);
                }
            }
        }

        let cols = Rect::from_min_size(pos2(rect.left(), head.bottom()), vec2(rect.width(), 24.0));
        self.column_header(ui, p, cols);

        let any_selected = !self.selected.is_empty() || !self.selected_dirs.is_empty();
        let batch_h = if any_selected { 52.0 } else { 0.0 };
        let list = Rect::from_min_max(pos2(rect.left(), cols.bottom()), pos2(rect.right(), rect.bottom() - batch_h));
        if rows.is_empty() {
            let text = if searching { tr("No matches in this set") } else { tr("No videos here") };
            p.text(list.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), theme::text_3());
        } else {
            ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical().id_salt(("manage_list", self.cwd.clone(), self.set)).auto_shrink(false).show_rows(
                    ui,
                    ROW_H,
                    rows.len(),
                    |ui, range| {
                        for row in &rows[range] {
                            self.draw_row(ui, row, d, out);
                        }
                    },
                );
            });
        }
        if any_selected {
            let bar = Rect::from_min_size(pos2(rect.left(), rect.bottom() - 46.0), vec2(rect.width(), 38.0));
            self.batch_bar(ui, p, bar, d);
        }
    }

    pub(super) fn breadcrumb(&mut self, ui: &mut egui::Ui, p: &egui::Painter, head: Rect, d: &Data) {
        let set_name = self.set.and_then(|id| self.sets.iter().find(|s| s.id == id)).map_or(tr("All folders"), |s| s.name.as_str()).to_string();
        let Some(cwd) = self.cwd.clone() else {
            p.text(pos2(head.left(), head.center().y), Align2::LEFT_CENTER, set_name, FontId::proportional(13.0), theme::text_2());
            return;
        };
        let root = d.folders.iter().map(|f| PathBuf::from(&f.path)).find(|r| cwd.starts_with(r));
        let Some(root) = root else { return };
        let mut stops: Vec<(String, Option<PathBuf>)> = vec![(set_name, None)];
        let mut at = root.clone();
        stops.push((base_name(&root.to_string_lossy()), Some(at.clone())));
        for part in cwd.strip_prefix(&root).into_iter().flatten() {
            at.push(part);
            stops.push((part.to_string_lossy().into_owned(), Some(at.clone())));
        }
        let mut x = head.left();
        let font = FontId::proportional(13.0);
        for (i, (label, target)) in stops.into_iter().enumerate() {
            if i > 0 {
                let sep = p.text(pos2(x, head.center().y), Align2::LEFT_CENTER, " / ", font.clone(), theme::text_3());
                x = sep.right();
            }
            let width = p.layout_no_wrap(label.clone(), font.clone(), theme::text()).size().x;
            let r = Rect::from_min_size(pos2(x, head.center().y - 12.0), vec2(width, 24.0));
            let resp = ui.interact(r, ui.scope_id().with(("crumb", i)), Sense::click());
            let color = if resp.hovered() { ACCENT } else { theme::text_2() };
            p.text(pos2(x, head.center().y), Align2::LEFT_CENTER, label, font.clone(), color);
            if resp.clicked() {
                self.cwd = target;
                self.clear_selection();
            }
            x += width;
        }
    }

    pub(super) fn column_header(&mut self, ui: &mut egui::Ui, p: &egui::Painter, r: Rect) {
        p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(0.5, theme::line()));
        let right = r.right() - 14.0;
        let columns = [
            (Col::Name, tr("Name"), Rect::from_min_max(pos2(r.left() + TEXT_X, r.top()), pos2(r.left() + 200.0, r.bottom())), Align2::LEFT_CENTER),
            (Col::Duration, tr("Duration"), column(r, right - COL_DATE - COL_SIZE, COL_DURATION), Align2::RIGHT_CENTER),
            (Col::Size, tr("Size"), column(r, right - COL_DATE, COL_SIZE), Align2::RIGHT_CENTER),
            (Col::Date, tr("Modified"), column(r, right, COL_DATE), Align2::RIGHT_CENTER),
        ];
        for (col, label, area, align) in columns {
            let resp = ui.interact(area, ui.scope_id().with(("col", label)), Sense::click());
            let on = self.col == col;
            let arrow = if !on { "" } else if self.descending { " ↓" } else { " ↑" };
            let color = if on { ACCENT } else if resp.hovered() { theme::text() } else { theme::text_3() };
            let at = if align == Align2::LEFT_CENTER { area.left_center() } else { area.right_center() };
            p.text(at, align, format!("{label}{arrow}"), FontId::proportional(11.0), color);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                if on {
                    self.descending = !self.descending;
                } else {
                    self.col = col;
                    self.descending = col != Col::Name;
                }
            }
        }
    }

    pub(super) fn draw_row(&mut self, ui: &mut egui::Ui, row: &Row, d: &Data, out: &mut Outcome) {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
        let p = ui.painter_at(r);
        if !matches!(row, Row::Header(_)) {
            p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(0.5, theme::line()));
        }
        let right = r.right() - 14.0;
        match row {
            Row::Header(text) => {
                p.text(pos2(r.left() + 4.0, r.bottom() - 12.0), Align2::LEFT_CENTER, text, FontId::proportional(11.0), theme::text_3());
            }
            Row::Folder { path, stats, parent, offline, root } => {
                let on = self.selected_dirs.contains(path);
                if on {
                    p.rect_filled(r, 0.0, theme::accent_alpha(26));
                } else if resp.hovered() && !*offline {
                    p.rect_filled(r, 0.0, theme::tint(6));
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if !*root {
                    let boxed = Rect::from_center_size(pos2(r.left() + 13.0, r.center().y), vec2(26.0, 30.0));
                    let tick = ui.interact(boxed, ui.scope_id().with(("tick_dir", path)), Sense::click());
                    draw_check(&p, boxed.center(), on, tick.hovered());
                    if tick.clicked() {
                        self.toggle_dir(path);
                    }
                }
                let icon = Rect::from_min_size(pos2(r.left() + THUMB_X + 10.0, r.center().y - 9.0), vec2(24.0, 18.0));
                draw_folder_icon(&p, icon);
                let name = base_name(&path.to_string_lossy());
                let sub = match parent {
                    Some(_) if *offline => tf("Disk not connected · {} videos remembered", &[&stats.count]),
                    Some(parent) => tf("{} videos · {}", &[&stats.count, parent]),
                    None => tf("{} videos", &[&stats.count]),
                };
                self.row_text(&p, r, &name, Some(&sub));
                if !*offline {
                    self.row_columns(&p, r, right, stats.duration, stats.size, stats.mtime);
                }
                if !*offline {
                    resp.context_menu(|ui| {
                        if ui.button(tr("Check this folder for duplicates")).clicked() {
                            self.check_folder(path.clone());
                            ui.close();
                        }
                    });
                }
                if resp.clicked() {
                    if *offline {
                        self.say(ui.ctx(), tr("Disk not connected. It comes back when you plug it in.").to_string(), None);
                    } else if !*root && ui.input(|i| i.modifiers.command) {
                        self.toggle_dir(path);
                    } else {
                        self.cwd = Some(path.clone());
                        self.clear_selection();
                        out.clear_search = true;
                    }
                }
            }
            Row::Video { id, with_path } => {
                let Some(v) = d.video(*id) else { return };
                let on = self.selected.contains(id);
                if on {
                    p.rect_filled(r, 0.0, theme::accent_alpha(26));
                } else if resp.hovered() {
                    p.rect_filled(r, 0.0, theme::tint(6));
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let boxed = Rect::from_center_size(pos2(r.left() + 13.0, r.center().y), vec2(26.0, 30.0));
                let tick = ui.interact(boxed, ui.scope_id().with(("tick", *id)), Sense::click());
                draw_check(&p, boxed.center(), on, tick.hovered());
                if tick.clicked() {
                    self.toggle(*id);
                }
                let thumb = Rect::from_min_size(pos2(r.left() + THUMB_X, r.center().y - 14.0), vec2(46.0, 28.0));
                self.draw_thumb(&p, thumb, *id, d);
                let parent = Path::new(&v.path).parent().map(|x| x.to_string_lossy().into_owned());
                let sub = parent.filter(|_| *with_path);
                self.row_text(&p, r, &v.title, sub.as_deref());
                self.row_columns(&p, r, right, v.duration, v.size, v.mtime);
                if resp.clicked() {
                    if ui.input(|i| i.modifiers.command) {
                        self.toggle(*id);
                    } else {
                        out.play = Some(v.path.clone());
                    }
                }
                resp.context_menu(|ui| {
                    if ui.button(tr("Play")).clicked() {
                        out.play = Some(v.path.clone());
                        ui.close();
                    }
                    if ui.button(tr("Show in file manager")).clicked() {
                        reveal_in_file_manager(&v.path);
                        ui.close();
                    }
                    if ui.button(tr("Rename")).clicked() {
                        let stem = Path::new(&v.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        self.dialog = Some(Dialog::Rename { id: *id, stem, error: None });
                        ui.close();
                    }
                    if ui.button(tr("Move to…")).clicked() {
                        self.open_move(vec![*id], Vec::new(), d, ui.ctx());
                        ui.close();
                    }
                    if ui.button(tr("Move to Trash")).clicked() {
                        self.dialog = Some(Dialog::Trash { ids: vec![*id], from_marks: false });
                        ui.close();
                    }
                });
            }
        }
    }

    pub(super) fn draw_thumb(&mut self, p: &egui::Painter, r: Rect, id: i64, d: &Data) {
        self.visible.push(id);
        match d.thumbs.get(&id) {
            Some(texture) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(*texture, r, uv, Color32::WHITE);
            }
            None => {
                p.rect_filled(r, 3.0, placeholder_color(id));
                crate::icons::draw(p, crate::icons::Icon::Play, r.center(), 10.0, Color32::from_white_alpha(170));
            }
        }
    }

    pub(super) fn row_text(&self, p: &egui::Painter, r: Rect, name: &str, sub: Option<&str>) {
        let width = r.width() - TEXT_X - COL_DURATION - COL_SIZE - COL_DATE - 24.0;
        let x = r.left() + TEXT_X;
        let title = elide(p, name, FontId::proportional(13.0), width);
        match sub {
            Some(sub) => {
                p.text(pos2(x, r.center().y - 8.0), Align2::LEFT_CENTER, title, FontId::proportional(13.0), theme::text());
                let text = elide(p, sub, FontId::proportional(11.0), width);
                p.text(pos2(x, r.center().y + 9.0), Align2::LEFT_CENTER, text, FontId::proportional(11.0), theme::text_2());
            }
            None => {
                p.text(pos2(x, r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), theme::text());
            }
        }
    }

    pub(super) fn row_columns(&self, p: &egui::Painter, r: Rect, right: f32, duration: f64, size: i64, mtime: i64) {
        let y = r.center().y;
        let font = FontId::monospace(11.0);
        let time = if duration > 0.0 { fmt_time(duration) } else { "—".to_string() };
        p.text(pos2(right - COL_DATE - COL_SIZE, y), Align2::RIGHT_CENTER, time, font.clone(), theme::text_2());
        p.text(pos2(right - COL_DATE, y), Align2::RIGHT_CENTER, format_size(size), font.clone(), theme::text_2());
        p.text(pos2(right, y), Align2::RIGHT_CENTER, format_date(mtime), font, theme::text_2());
    }

    pub(super) fn batch_bar(&mut self, ui: &mut egui::Ui, p: &egui::Painter, bar: Rect, d: &Data) {
        p.rect_filled(bar, 8.0, theme::panel());
        p.rect_stroke(bar, 8.0, Stroke::new(0.5, ACCENT), StrokeKind::Inside);
        let size: i64 = d.videos.iter().filter(|v| self.selected.contains(&v.id)).map(|v| v.size).sum();
        let dirs = self.selected_dirs.len();
        let text = if dirs > 0 {
            tf("{} folders, {} videos selected", &[&dirs, &self.selected.len()])
        } else {
            tf("{} selected · {}", &[&self.selected.len(), &format_size(size)])
        };
        p.text(pos2(bar.left() + 12.0, bar.center().y), Align2::LEFT_CENTER, text, FontId::proportional(13.0), theme::text());
        let mut x = bar.right() - 8.0;
        if button(ui, p, &mut x, bar.center().y, "sel_clear", tr("Clear selection"), false) {
            self.clear_selection();
        }
        let ids: Vec<i64> = self.selected.iter().copied().collect();
        if dirs == 0 {
            if button(ui, p, &mut x, bar.center().y, "sel_trash", tr("Move to Trash"), false) {
                self.dialog = Some(Dialog::Trash { ids: ids.clone(), from_marks: false });
            }
            if button(ui, p, &mut x, bar.center().y, "sel_collect", tr("Add to favorites"), false) {
                self.dialog = Some(Dialog::Collect { ids: ids.clone(), picked: Vec::new() });
            }
            if button(ui, p, &mut x, bar.center().y, "sel_tag", tr("Add tag"), false) {
                self.dialog = Some(Dialog::Tag { ids: ids.clone(), name: String::new(), error: None });
            }
        }
        if button(ui, p, &mut x, bar.center().y, "sel_move", tr("Move to…"), true) {
            let folders = self.selected_dirs.iter().cloned().collect();
            self.open_move(ids, folders, d, ui.ctx());
        }
    }

    pub(super) fn toggle_dir(&mut self, path: &Path) {
        if !self.selected_dirs.remove(path) {
            self.selected_dirs.insert(path.to_path_buf());
        }
    }

    pub(super) fn toggle(&mut self, id: i64) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
    }

    pub(super) fn check_folder(&mut self, path: PathBuf) {
        self.dup.scope = Some(path);
        self.page = Page::Duplicates;
        self.clear_selection();
    }
}
