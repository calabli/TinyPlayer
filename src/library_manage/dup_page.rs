//! The Duplicates page: searching for likely duplicates and marking which to remove.

use super::*;

/// The duplicate search: its options, results and what is marked.
pub(super) struct Duplicates {
    pub(super) options: Options,
    pub(super) show: Show,
    pub(super) groups: Vec<Group>,
    pub(super) ignored: Option<HashSet<String>>,
    pub(super) marked: HashSet<i64>,
    /// What `groups` was found from; None until the first search.
    pub(super) searched: Option<Searched>,
    /// Only look for duplicates under this folder, and in its subfolders.
    pub(super) scope: Option<PathBuf>,
    pub(super) searching: Option<(Receiver<Vec<Group>>, Arc<Comparing>)>,
}

impl Default for Duplicates {
    fn default() -> Self {
        Self {
            options: Options { duration: true, size: true, name: true, level: Level::Normal },
            show: Show::All,
            groups: Vec::new(),
            ignored: None,
            marked: HashSet::new(),
            searched: None,
            scope: None,
            searching: None,
        }
    }
}

/// Whether a video counts for a check limited to `scope` and what's under it.
pub(super) fn in_scope(path: &str, scope: Option<&Path>) -> bool {
    scope.is_none_or(|dir| Path::new(path).starts_with(dir))
}

/// The marks that still make sense: on a video that `exists`, in one of
/// `groups`, with another video of its group left unmarked. A group with
/// nothing left to keep loses all of its marks.
fn valid_marks<'a>(groups: impl Iterator<Item = &'a Group>, marked: &HashSet<i64>, exists: impl Fn(i64) -> bool) -> HashSet<i64> {
    let mut valid = HashSet::new();
    for group in groups {
        let (going, staying): (Vec<i64>, Vec<i64>) = group.ids.iter().copied().filter(|id| exists(*id)).partition(|id| marked.contains(id));
        if !staying.is_empty() {
            valid.extend(going);
        }
    }
    valid
}

impl Manager {
    /// Drops marks that outlived their group. Without this, a video marked as
    /// one of two copies would still go after the other copy was deleted.
    pub(super) fn prune_marks(&mut self, d: &Data) {
        if self.dup.marked.is_empty() {
            return;
        }
        let ignored = self.dup.ignored.get_or_insert_with(|| d.lib.ignored_duplicates());
        let groups = self.dup.groups.iter().filter(|g| !ignored.contains(&g.key()));
        self.dup.marked = valid_marks(groups, &self.dup.marked, |id| d.video(id).is_some());
    }

    pub(super) fn refresh_groups(&mut self, ctx: &egui::Context, d: &Data) {
        if let Some((rx, _)) = &self.dup.searching {
            match rx.try_recv() {
                Ok(groups) => {
                    self.dup.groups = groups;
                    self.dup.searching = None;
                    self.prune_marks(d);
                }
                Err(mpsc::TryRecvError::Disconnected) => self.dup.searching = None,
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after_secs(0.05),
            }
        }
        let roots = self.root_ids(d.folders);
        let wanted = (self.dup.options, d.revision, self.set, roots.len(), self.dup.scope.clone());
        if self.dup.searched.as_ref() == Some(&wanted) {
            return;
        }
        self.dup.searched = Some(wanted);
        self.prune_marks(d);
        let items: Vec<Item> = d
            .videos
            .iter()
            .filter(|v| roots.contains(&v.folder_id))
            .filter(|v| in_scope(&v.path, self.dup.scope.as_deref()))
            .map(|v| Item { id: v.id, name: v.title.clone(), duration: v.duration, size: v.size })
            .collect();
        if let Some((_, old)) = &self.dup.searching {
            old.cancel.store(true, Ordering::Relaxed);
        }
        let options = self.dup.options;
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let comparing = Arc::new(Comparing::default());
        let progress = comparing.clone();
        let started = std::thread::Builder::new().name("duplicates".into()).spawn(move || {
            let groups = duplicates::find_with(&items, options, &progress);
            if !progress.cancel.load(Ordering::Relaxed) {
                let _ = tx.send(groups);
            }
            wake.request_repaint();
        });
        self.dup.searching = started.is_ok().then_some((rx, comparing));
    }

    pub(super) fn duplicates_page(&mut self, ui: &mut egui::Ui, p: &egui::Painter, rect: Rect, d: &Data, out: &mut Outcome) {
        self.refresh_groups(ui.ctx(), d);
        if self.dup.ignored.is_none() {
            self.dup.ignored = Some(d.lib.ignored_duplicates());
        }
        let ignored = self.dup.ignored.clone().unwrap_or_default();
        let groups: Vec<Group> = self.dup.groups.iter().filter(|g| !ignored.contains(&g.key())).cloned().collect();
        let rect = rect.shrink2(vec2(16.0, 0.0));
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), BAR_H));
        let marked: Vec<&Video> = d.videos.iter().filter(|v| self.dup.marked.contains(&v.id)).collect();
        let size: i64 = marked.iter().map(|v| v.size).sum();
        let summary = if let Some((_, comparing)) = &self.dup.searching {
            let percent = (comparing.fraction() * 100.0) as u32;
            tf("Comparing {}%", &[&percent])
        } else {
            tf("{} possible groups, {} marked, {} to free", &[&groups.len(), &marked.len(), &format_size(size)])
        };
        p.text(pos2(head.left(), head.center().y), Align2::LEFT_CENTER, summary, FontId::proportional(13.0), theme::text_2());
        let mut x = head.right();
        if button(ui, p, &mut x, head.center().y, "dup_apply", tr("Handle marked"), true) {
            if self.dup.searching.is_some() {
                self.say(ui.ctx(), tr("Still comparing. Try again when it's done").to_string(), None);
            } else if marked.is_empty() {
                self.say(ui.ctx(), tr("Mark videos for the Trash first").to_string(), None);
            } else {
                self.dialog = Some(Dialog::Trash { ids: marked.iter().map(|v| v.id).collect(), from_marks: true });
            }
        }

        let mut top = head.bottom();
        if let Some(scope) = self.dup.scope.clone() {
            let line = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 28.0));
            let text = tf("Only checking: {}", &[&scope.to_string_lossy()]);
            let shown = elide(p, &text, FontId::proportional(12.0), line.width() - 130.0);
            p.text(line.left_center(), Align2::LEFT_CENTER, shown, FontId::proportional(12.0), ACCENT);
            let mut x = line.right();
            if button(ui, p, &mut x, line.center().y, "dup_all", tr("Check everything"), false) {
                self.dup.scope = None;
            }
            top = line.bottom() + 4.0;
        }
        let bar = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 30.0));
        self.duplicate_filters(ui, p, bar, &groups);

        let list = Rect::from_min_max(pos2(rect.left(), bar.bottom() + 6.0), rect.max);
        let chosen = self.dup.options.duration || self.dup.options.size || self.dup.options.name;
        let shown: Vec<&Group> = groups
            .iter()
            .filter(|g| match self.dup.show {
                Show::All => true,
                Show::Strong => g.strong(),
                Show::Weak => !g.strong(),
            })
            .take(MAX_GROUPS_SHOWN)
            .collect();
        if !chosen || (shown.is_empty() && self.dup.searching.is_none()) {
            let text = if chosen { tr("No possible duplicates found") } else { tr("Choose at least one test") };
            p.text(list.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), theme::text_3());
            return;
        }
        let shown: Vec<Group> = shown.into_iter().cloned().collect();
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt("dup_list").auto_shrink(false).show(ui, |ui| {
                for group in &shown {
                    self.draw_group(ui, group, d, out);
                }
            });
        });
    }

    pub(super) fn duplicate_filters(&mut self, ui: &mut egui::Ui, p: &egui::Painter, bar: Rect, groups: &[Group]) {
        let y = bar.center().y;
        let mut x = bar.left();
        p.text(pos2(x, y), Align2::LEFT_CENTER, tr("Compare"), FontId::proportional(12.0), theme::text_2());
        x += 34.0;
        for (i, label) in [tr("Duration"), tr("Size"), tr("Name")].into_iter().enumerate() {
            let flag = match i {
                0 => &mut self.dup.options.duration,
                1 => &mut self.dup.options.size,
                _ => &mut self.dup.options.name,
            };
            if chip(ui, p, &mut x, y, ("dup_use", i), label, *flag) {
                *flag = !*flag;
            }
        }
        x += 12.0;
        for (level, label) in LEVELS {
            if chip(ui, p, &mut x, y, ("dup_level", label), tr(label), self.dup.options.level == level) {
                self.dup.options.level = level;
            }
        }
        x += 12.0;
        let strong = groups.iter().filter(|g| g.strong()).count();
        let filters = [
            (Show::All, tf("All {}", &[&groups.len()])),
            (Show::Strong, tf("Likely {}", &[&strong])),
            (Show::Weak, tf("Possible {}", &[&(groups.len() - strong)])),
        ];
        for (show, label) in filters {
            if chip(ui, p, &mut x, y, ("dup_show", label.as_str()), &label, self.dup.show == show) {
                self.dup.show = show;
            }
        }
    }

    pub(super) fn draw_group(&mut self, ui: &mut egui::Ui, group: &Group, d: &Data, out: &mut Outcome) {
        let width = ui.available_width();
        let mut videos: Vec<&Video> = group.ids.iter().filter_map(|id| d.video(*id)).collect();
        videos.sort_by_key(|v| std::cmp::Reverse(v.size));
        let (head, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
        let p = ui.painter_at(head);
        p.rect_filled(head, egui::CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, theme::panel());
        let badge = if group.strong() { tr("Likely duplicates") } else { tr("Possible duplicates") };
        let color = if group.strong() { Color32::from_rgb(0xF6, 0xD9, 0x8B) } else { theme::text_2() };
        let g = p.text(pos2(head.left() + 10.0, head.center().y), Align2::LEFT_CENTER, badge, FontId::proportional(12.0), color);
        let mut reasons = Vec::new();
        if group.reasons.duration {
            reasons.push(tr("Similar length"));
        }
        if group.reasons.size {
            reasons.push(tr("Similar size"));
        }
        if group.reasons.name {
            reasons.push(tr("Similar name"));
        }
        p.text(pos2(g.right() + 10.0, head.center().y), Align2::LEFT_CENTER, reasons.join(" · "), FontId::proportional(11.0), ACCENT);
        let mut x = head.right() - 8.0;
        if button(ui, &p, &mut x, head.center().y, &format!("dup_no_{}", group.key()), tr("Not duplicates"), false) {
            let key = group.key();
            d.lib.ignore_duplicate(&key, true);
            self.dup.ignored = None;
            for id in &group.ids {
                self.dup.marked.remove(id);
            }
            self.say(ui.ctx(), tr("Remembered: these aren't duplicates").to_string(), Some(Undo::Ignored(key)));
        }

        for v in &videos {
            let (r, resp) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
            if !ui.is_rect_visible(r) {
                continue;
            }
            let p = ui.painter_at(r);
            p.line_segment([r.left_top(), r.right_top()], Stroke::new(0.5, theme::line()));
            if resp.hovered() {
                p.rect_filled(r, 0.0, theme::tint(6));
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let thumb = Rect::from_min_size(pos2(r.left() + 10.0, r.center().y - 14.0), vec2(46.0, 28.0));
            self.draw_thumb(&p, thumb, v.id, d);
            let text_w = r.width() - 296.0;
            let title = elide(&p, &base_name(&v.path), FontId::proportional(13.0), text_w);
            p.text(pos2(r.left() + 66.0, r.center().y - 8.0), Align2::LEFT_CENTER, title, FontId::proportional(13.0), theme::text());
            let dir = Path::new(&v.path).parent().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            p.text(pos2(r.left() + 66.0, r.center().y + 9.0), Align2::LEFT_CENTER, elide(&p, &dir, FontId::proportional(11.0), text_w), FontId::proportional(11.0), theme::text_2());
            let font = FontId::monospace(11.0);
            let right = r.right() - 110.0;
            let time = if v.duration > 0.0 { fmt_time(v.duration) } else { "—".to_string() };
            p.text(pos2(right - 70.0, r.center().y), Align2::RIGHT_CENTER, time, font.clone(), theme::text_2());
            p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, format_size(v.size), font, theme::text_2());

            let on = self.dup.marked.contains(&v.id);
            let label = if on { tr("Move to Trash") } else { tr("Keep") };
            let x = r.right() - 8.0;
            if toggle_button(ui, &p, x, r.center().y, ("dup_mark", v.id), label, on) {
                let kept = videos.iter().filter(|o| !self.dup.marked.contains(&o.id)).count();
                if on {
                    self.dup.marked.remove(&v.id);
                } else if kept > 1 {
                    self.dup.marked.insert(v.id);
                } else {
                    self.say(ui.ctx(), tr("Keep at least one video in each group").to_string(), None);
                }
            } else if resp.clicked() {
                out.play = Some(v.path.clone());
            }
        }
        ui.add_space(10.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplicates::Reasons;

    fn group(ids: &[i64]) -> Group {
        Group { ids: ids.to_vec(), reasons: Reasons::default() }
    }

    #[test]
    fn a_mark_goes_once_its_group_has_nothing_else_to_keep() {
        let marks = |ids: &[i64]| -> HashSet<i64> { ids.iter().copied().collect() };
        let groups = [group(&[1, 2]), group(&[3, 4, 5])];
        let all = |_| true;
        assert_eq!(valid_marks(groups.iter(), &marks(&[1, 3, 4]), all), marks(&[1, 3, 4]));
        // The other copy was deleted meanwhile.
        assert_eq!(valid_marks(groups.iter(), &marks(&[1, 3]), |id| id != 2), marks(&[3]));
        // Marked under other options, when these weren't one group.
        assert_eq!(valid_marks(groups.iter(), &marks(&[1, 2, 5]), all), marks(&[5]));
        // No longer in any group.
        assert_eq!(valid_marks(groups[..1].iter(), &marks(&[1, 3]), all), marks(&[1]));
    }
}
