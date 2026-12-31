//! The tag editor, the collection picker, and the question before a folder goes.

use super::*;

/// Asked before a watched folder leaves the library.
pub(super) struct FolderRemoval {
    id: i64,
    path: String,
    /// Videos that leave with it, and those that lose tags or favorites.
    videos: usize,
    marked: usize,
    failed: bool,
}

/// The library page's small windows.
pub(super) struct Popups {
    /// (video id, text being typed, focus requested yet)
    pub(super) tag_edit: Option<(i64, String, bool)>,
    pub(super) tag_edit_pos: egui::Pos2,
    /// Collection picker opened from a card's star: (video id, anchor).
    pub(super) fav_picker: Option<(i64, egui::Pos2)>,
    /// True on the frame the picker opened, so the opening click doesn't
    /// count as a click outside it.
    pub(super) fav_picker_fresh: bool,
    /// New-collection name typed inside the picker (separate from the nav's).
    pub(super) fav_new_name: String,
    pub(super) remove_folder: Option<FolderRemoval>,
}

impl Default for Popups {
    fn default() -> Self {
        Self { tag_edit: None, tag_edit_pos: pos2(0.0, 0.0), fav_picker: None, fav_picker_fresh: false, fav_new_name: String::new(), remove_folder: None }
    }
}

pub(super) fn popup_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(theme::panel())
        .stroke(Stroke::new(0.5, ACCENT))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
}

pub(super) fn toggle_tag(sel: &mut Vec<String>, tag: &str) {
    if let Some(i) = sel.iter().position(|t| t.eq_ignore_ascii_case(tag)) {
        sel.remove(i);
    } else {
        sel.push(tag.to_string());
    }
}

impl LibraryView {
    /// Asks before a watched folder is removed: tags and favorites can't be
    /// had back by adding it again.
    pub(super) fn ask_to_remove_folder(&mut self, id: i64) {
        let Some(folder) = self.folders.iter().find(|f| f.id == id) else { return };
        let Some(Ok((videos, marked))) = self.lib.as_ref().map(|l| l.folder_removal(id)) else { return };
        self.popups.remove_folder = Some(FolderRemoval { id, path: folder.path.clone(), videos, marked, failed: false });
    }

    pub(super) fn folder_removal_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut ask) = self.popups.remove_folder.take() else { return };
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new(ui.scope_id().with("remove_folder")).show(ui.ctx(), |ui| {
            ui.set_width(420.0);
            ui.label(tf("Remove \"{}\" from the library?", &[&base_name(&ask.path)]));
            ui.add_space(4.0);
            ui.colored_label(theme::text_2(), &ask.path);
            ui.add_space(4.0);
            ui.colored_label(theme::text_2(), tf("{} videos leave the library. The files stay on disk.", &[&ask.videos]));
            if ask.marked > 0 {
                ui.add_space(4.0);
                ui.colored_label(library_manage::MARKED, tf("{} videos lose their tags and favorites. Adding the folder again doesn't bring those back.", &[&ask.marked]));
            }
            if ask.failed {
                ui.add_space(4.0);
                ui.colored_label(library_manage::MARKED, tr("Couldn't remove the folder. Try again in a moment."));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                close |= ui.button(tr("Cancel")).clicked();
                if ui.button(tr("Remove folder")).clicked() && let Some(lib) = &self.lib {
                    match lib.remove_folder(ask.id) {
                        Ok(()) => {
                            self.dirty = true;
                            self.rescan = true;
                            close = true;
                        }
                        Err(err) => {
                            eprintln!("Cannot remove the folder: {err}");
                            ask.failed = true;
                        }
                    }
                }
            });
        });
        if !close {
            self.popups.remove_folder = Some(ask);
        }
    }

    /// Small popup for typing a new tag.
    pub(super) fn tag_editor(&mut self, ui: &mut egui::Ui) {
        let Some((id, mut text, focused)) = self.popups.tag_edit.take() else { return };
        let mut keep = true;
        let mut commit = false;
        egui::Area::new(ui.scope_id().with("tag_editor"))
            .order(egui::Order::Foreground)
            .fixed_pos(self.popups.tag_edit_pos)
            .show(ui.ctx(), |ui| {
                popup_frame().show(ui, |ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .hint_text(tr("Type a tag, press Enter"))
                            .frame(egui::Frame::NONE)
                            .text_color(theme::text())
                            .font(FontId::proportional(13.0))
                            .desired_width(180.0),
                    );
                    if !focused {
                        r.request_focus();
                    }
                    if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter)) {
                        commit = true;
                        keep = false;
                    } else if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) || (focused && r.lost_focus()) {
                        keep = false;
                    }
                });
            });
        if commit && !text.trim().is_empty() {
            if let Some(lib) = &self.lib {
                lib.add_tag(id, &text);
            }
            self.dirty = true;
        }
        if keep {
            self.popups.tag_edit = Some((id, text, true));
        }
    }

    /// Checklist of collections for one video, opened from its star.
    pub(super) fn favorite_picker(&mut self, ui: &mut egui::Ui) {
        let Some((vid, at)) = self.popups.fav_picker else { return };
        let Some(v) = self.video(vid) else {
            self.popups.fav_picker = None;
            return;
        };
        let in_cols = v.collections.clone();
        let mut toggles: Vec<(i64, bool)> = Vec::new();
        let mut create: Option<String> = None;
        let mut close = false;
        let area = egui::Area::new(ui.scope_id().with("fav_picker"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                popup_frame().show(ui, |ui| {
                    ui.set_width(190.0);
                    ui.label(egui::RichText::new(tr("Add to")).size(11.0).color(theme::text_3()));
                    ui.add_space(4.0);
                    for c in &self.collections {
                        let on = in_cols.contains(&c.id);
                        let (r, resp) = ui.allocate_exact_size(vec2(190.0, 26.0), Sense::click());
                        let p = ui.painter();
                        if resp.hovered() {
                            p.rect_filled(r, 4.0, theme::tint(10));
                        }
                        let bx = Rect::from_center_size(pos2(r.left() + 12.0, r.center().y), vec2(13.0, 13.0));
                        if on {
                            p.rect_filled(bx, 3.0, ACCENT);
                            p.line_segment([bx.center() + vec2(-3.5, 0.0), bx.center() + vec2(-1.0, 2.5)], Stroke::new(1.6, Color32::WHITE));
                            p.line_segment([bx.center() + vec2(-1.0, 2.5), bx.center() + vec2(3.5, -2.5)], Stroke::new(1.6, Color32::WHITE));
                        } else {
                            p.rect_stroke(bx, 3.0, Stroke::new(1.0, theme::text_3()), StrokeKind::Inside);
                        }
                        p.text(pos2(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, crate::library::collection_label(&c.name), FontId::proportional(13.0), theme::text());
                        if resp.clicked() {
                            toggles.push((c.id, !on));
                        }
                    }
                    ui.add_space(4.0);
                    ui.separator();
                    let name = &mut self.popups.fav_new_name;
                    let r = ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(tr("+ New collection, press Enter"))
                            .frame(egui::Frame::NONE)
                            .text_color(theme::text())
                            .font(FontId::proportional(12.0))
                            .desired_width(190.0),
                    );
                    if r.has_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter)) && !name.trim().is_empty() {
                        create = Some(name.clone());
                    }
                });
            });
        // Close on Esc or a click outside the popup.
        let fresh = std::mem::take(&mut self.popups.fav_picker_fresh);
        let outside = !fresh
            && ui.ctx().input(|i| i.pointer.any_click())
            && ui.ctx().input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p));
        if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) || (outside && toggles.is_empty()) {
            close = true;
        }
        if let Some(lib) = &self.lib {
            for (cid, on) in toggles {
                lib.set_in_collection(cid, vid, on);
                self.dirty = true;
            }
            if let Some(name) = create {
                if let Some(cid) = lib.create_collection(&name) {
                    lib.set_in_collection(cid, vid, true);
                }
                self.popups.fav_new_name.clear();
                self.dirty = true;
            }
        }
        if close {
            self.popups.fav_picker = None;
            self.popups.fav_new_name.clear();
        }
    }
}
