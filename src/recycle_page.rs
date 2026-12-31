//! The Recycle bin page of the settings window: what was deleted from the
//! player, with restore and permanent delete for one, several or all, and
//! how long things stay before they're emptied.

mod worker;
use worker::{Batch, Operation};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use crate::library_ui::thumbs::Thumbs;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::history::Settings;
use crate::i18n::{tf, tr};
use crate::library::Library;
use crate::library::trash::Entry;
use crate::settings_panel::segment;
use crate::theme::{self, ACCENT};

/// The page rereads the bin this often while it's open, for videos deleted
/// meanwhile in this or another window.
const REFRESH_SECS: f64 = 3.0;
/// How often it checks which original folders are still there.
const FOLDERS_SECS: f64 = 30.0;
const DANGER: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);
const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x9F, 0x0A);
const ROW_H: f32 = 52.0;
const HEAD_H: f32 = 28.0;
const THUMB: egui::Vec2 = vec2(64.0, 36.0);
/// Choices for how long a video stays; 0 is never emptied by itself.
const KEEP_DAYS: [u32; 3] = [7, 30, 0];

#[derive(Default, Clone, Copy, PartialEq)]
enum Sort {
    #[default]
    Deleted,
    Size,
    Name,
}

enum Confirm {
    /// Delete these for good.
    Purge(Vec<i64>, i64, usize),
}

#[derive(Default)]
pub struct BinState {
    batch: Option<Batch>,
    report: Option<worker::Report>,
    entries: Vec<Entry>,
    filtered: Option<(String, Sort, Rc<Vec<Entry>>)>,
    loaded_at: Option<f64>,
    query: String,
    sort: Sort,
    selected: HashSet<i64>,
    /// For Shift+click ranges.
    anchor: Option<i64>,
    confirm: Option<Confirm>,
    thumbs: Thumbs,
    folders: Folders,
    note: Option<(String, f64)>,
}

/// Which original folders are gone, so that a restore makes them again.
/// Looked up on a thread: a server that's off can take seconds to say so.
#[derive(Default)]
struct Folders {
    gone: HashSet<String>,
    checked_at: Option<f64>,
    rx: Option<mpsc::Receiver<HashSet<String>>>,
}

impl Folders {
    fn check(&mut self, ctx: &egui::Context, entries: &[Entry], now: f64) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(gone) => self.gone = gone,
                Err(mpsc::TryRecvError::Disconnected) => {}
                Err(mpsc::TryRecvError::Empty) => return,
            }
            self.rx = None;
        }
        if self.checked_at.is_some_and(|at| now - at < FOLDERS_SECS) {
            return;
        }
        self.checked_at = Some(now);
        let folders: HashSet<String> = entries.iter().map(Entry::folder).collect();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new().name("bin-folders".into()).spawn(move || {
            let _ = tx.send(folders.into_iter().filter(|dir| !Path::new(dir).is_dir()).collect());
            wake.request_repaint();
        });
        match spawned {
            Ok(_) => self.rx = Some(rx),
            Err(err) => eprintln!("Cannot check the original folders: {err}"),
        }
    }
}

/// What the rest of the app has to know.
#[derive(Default)]
pub struct BinActions {
    pub settings_changed: bool,
}

/// A file size as shown on the player's top bar and in the recycle bin.
pub fn size_text(bytes: i64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes.max(0) as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.0} KB", (b / 1024.0).max(1.0))
    }
}

fn ago_text(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => tr("Just now").to_string(),
        60..3600 => tf("{} min ago", &[&(secs / 60)]),
        3600..86_400 => tf("{} h ago", &[&(secs / 3600)]),
        86_400..172_800 => tr("Yesterday").to_string(),
        _ => tf("{} days ago", &[&(secs / 86_400)]),
    }
}

fn duration_text(secs: f64) -> String {
    let s = secs.max(0.0) as i64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

impl BinState {
    /// Closes the confirm dialog, if one is open. For Esc, which would
    /// otherwise close the whole settings window under it.
    pub fn cancel_dialog(&mut self) -> bool {
        self.confirm.take().is_some() || self.report.take().is_some()
    }

    fn reload(&mut self, lib: &Library, now: f64) {
        let entries = match lib.bin_entries() {
            Ok(entries) => entries,
            Err(err) => {
                self.loaded_at = Some(now);
                self.say(err.to_string(), now);
                return;
            }
        };
        self.loaded_at = Some(now);
        if self.entries == entries {
            return;
        }
        self.entries = entries;
        self.filtered = None;
        self.folders.checked_at = None;
        let ids: HashSet<i64> = self.entries.iter().map(|e| e.id).collect();
        self.selected.retain(|id| ids.contains(id));
        if let Some(Confirm::Purge(pending, _, _)) = &self.confirm
            && pending.iter().any(|id| !ids.contains(id)) {
                self.confirm = None;
            }
        self.thumbs.retain(&ids);
    }

    /// The entries the search lets through, in the chosen order.
    fn visible(&mut self) -> Rc<Vec<Entry>> {
        if let Some((query, sort, visible)) = &self.filtered
            && *query == self.query && *sort == self.sort {
                return Rc::clone(visible);
            }
        let q = self.query.trim().to_lowercase();
        let mut v: Vec<&Entry> = self.entries.iter()
            .filter(|e| q.is_empty() || e.original.to_lowercase().contains(&q))
            .collect();
        match self.sort {
            Sort::Deleted => {}
            Sort::Size => v.sort_by_key(|e| std::cmp::Reverse(e.size)),
            Sort::Name => v.sort_by(|a, b| crate::playlist::natural_cmp(&a.name(), &b.name())),
        }
        let shown: HashSet<_> = v.iter().map(|entry| entry.id).collect();
        self.selected.retain(|id| shown.contains(id));
        self.anchor = self.anchor.filter(|id| shown.contains(id));
        let visible = Rc::new(v.into_iter().cloned().collect());
        self.filtered = Some((self.query.clone(), self.sort, Rc::clone(&visible)));
        visible
    }

    fn confirm_purge(&mut self, ids: HashSet<i64>) {
        let mut size = 0;
        let mut skipped = 0;
        let mut verified = Vec::new();
        for entry in self.entries.iter().filter(|e| ids.contains(&e.id)) {
            // With no file left there is nothing to verify.
            if entry.verified || entry.gone() {
                size += entry.size;
                verified.push(entry.id);
            } else {
                skipped += 1;
            }
        }
        if verified.is_empty() {
            self.report = Some(worker::Report::legacy());
        } else {
            self.confirm = Some(Confirm::Purge(verified, size, skipped));
        }
    }

    fn say(&mut self, text: String, now: f64) {
        self.note = Some((text, now));
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    panel: Rect,
    nav_right: f32,
    st: &mut BinState,
    lib: Option<&Library>,
    settings: &mut Settings,
    now: f64,
) -> BinActions {
    let mut out = BinActions::default();
    let left = nav_right + 20.0;
    let right = panel.right() - 20.0;
    let Some(lib) = lib else {
        p.text(pos2(left, panel.top() + 80.0), Align2::LEFT_CENTER, tr("The library couldn't be opened."), FontId::proportional(12.5), theme::text_2());
        return out;
    };
    if let Some(batch) = &st.batch {
        batch.draw(ui, p, panel);
        return out;
    }
    if let Some(report) = st.report.take() {
        report.draw(st, ui, panel, nav_right, now);
        return out;
    }
    if st.loaded_at.is_none_or(|at| now - at > REFRESH_SECS) {
        st.reload(lib, now);
    }
    st.folders.check(ui.ctx(), &st.entries, now);
    ui.ctx().request_repaint_after_secs(REFRESH_SECS as f32);
    let (tools_y, foot_y) = draw_controls(ui, p, panel, nav_right, st, settings, now, &mut out);
    // The list.
    let list = Rect::from_min_max(pos2(left, tools_y + 24.0), pos2(right, foot_y - 22.0));
    p.rect_filled(list, 12.0, theme::panel());
    if st.entries.is_empty() {
        p.text(list.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, tr("The recycle bin is empty"), FontId::proportional(13.5), theme::text_2());
        p.text(list.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, tr("Videos deleted in the player wait here first"), FontId::proportional(12.0), theme::text_3());
        draw_note(p, st, list, now, ui.ctx());
        return out;
    }

    let visible = st.visible();
    let cols = Columns::new(list);
    // Header row with select-all.
    let head = Rect::from_min_size(list.min, vec2(list.width(), HEAD_H));
    let vis_sel = visible.iter().filter(|e| st.selected.contains(&e.id)).count();
    let all_state = if vis_sel == 0 { Check::Off } else if vis_sel == visible.len() { Check::On } else { Check::Mixed };
    if checkbox(ui, p, cols.check(head), "bin_all", all_state) {
        if all_state == Check::On {
            for e in visible.iter() {
                st.selected.remove(&e.id);
            }
        } else {
            st.selected.extend(visible.iter().map(|e| e.id));
        }
    }
    let hf = FontId::proportional(11.0);
    p.text(pos2(cols.name_left, head.center().y), Align2::LEFT_CENTER, tr("Video · original folder"), hf.clone(), theme::text_3());
    p.text(pos2(cols.size_right, head.center().y), Align2::RIGHT_CENTER, tr("Size"), hf.clone(), theme::text_3());
    p.text(pos2(cols.when_right, head.center().y), Align2::RIGHT_CENTER, tr("Deleted"), hf.clone(), theme::text_3());
    p.text(pos2(cols.left_right, head.center().y), Align2::RIGHT_CENTER, tr("Time left"), hf, theme::text_3());
    p.line_segment([pos2(list.left(), head.bottom()), pos2(list.right(), head.bottom())], Stroke::new(0.5, theme::line()));

    let body = Rect::from_min_max(pos2(list.left(), head.bottom()), list.max);
    let input = draw_rows(ui, st, body, &visible, settings);

    apply_actions(ui, p, panel, list, st, now, &visible, input);
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_controls(
    ui: &mut egui::Ui, p: &egui::Painter, panel: Rect, nav_right: f32,
    st: &mut BinState, settings: &mut Settings, now: f64, out: &mut BinActions,
) -> (f32, f32) {
    let left = nav_right + 20.0;
    let right = panel.right() - 20.0;
    let total: i64 = st.entries.iter().map(|e| e.size).sum();
    let count = st.entries.len();

    // Header: the count beside the title, then Restore all and Empty.
    let head_y = panel.top() + 24.0;
    let title_w = p.layout_no_wrap(tr("Recycle bin").to_string(), FontId::proportional(16.0), theme::text()).size().x;
    if count > 0 {
        let summary = tf("{} videos · {}", &[&count, &size_text(total)]);
        p.text(pos2(nav_right + 24.0 + title_w + 10.0, head_y + 1.0), Align2::LEFT_CENTER, summary, FontId::proportional(11.5), theme::text_3());
    }
    let mut x = panel.right() - 46.0;
    let enabled = count > 0 && st.confirm.is_none() && st.query.trim().is_empty();
    if button(ui, p, &mut x, head_y, "bin_empty", tr("Empty recycle bin"), Style::DangerOutline, enabled) {
        st.confirm_purge(st.entries.iter().map(|e| e.id).collect());
    }
    if button(ui, p, &mut x, head_y, "bin_restore_all", tr("Restore all"), Style::Plain, enabled) {
        let ids: Vec<i64> = st.entries.iter().map(|e| e.id).collect();
        st.start_batch(ui.ctx(), ids, Operation::Restore, now);
    }

    // Search and sort.
    let tools_y = panel.top() + 60.0;
    let sort_labels = [tr("Date deleted"), tr("Size"), tr("Name")];
    let sort_row = Rect::from_min_max(pos2(left, tools_y - 14.0), pos2(right, tools_y + 14.0));
    let sort_w: f32 = sort_labels.iter().map(|l| p.layout_no_wrap(l.to_string(), FontId::proportional(12.0), theme::text()).size().x + 20.0).sum::<f32>() + 6.0;
    let sel = [Sort::Deleted, Sort::Size, Sort::Name].iter().position(|s| *s == st.sort).unwrap_or(0);
    if let Some(i) = segment(ui, p, sort_row, "bin_sort", &sort_labels, sel, count > 0) {
        st.sort = [Sort::Deleted, Sort::Size, Sort::Name][i];
    }
    let search = Rect::from_min_max(pos2(left, tools_y - 13.0), pos2(right - sort_w - 10.0, tools_y + 13.0));
    p.rect_filled(search, 8.0, theme::panel());
    p.rect_stroke(search, 8.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
    let field = Rect::from_min_max(search.min + vec2(10.0, 4.0), search.max - vec2(8.0, 4.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| {
        ui.add_enabled(
            st.confirm.is_none(),
            egui::TextEdit::singleline(&mut st.query)
                .hint_text(tr("Search names or folders"))
                .frame(egui::Frame::NONE)
                .text_color(theme::text())
                .font(FontId::proportional(12.0))
                .desired_width(field.width()),
        );
    });

    // Footer: how long things stay.
    let foot_y = panel.bottom() - 26.0;
    p.text(pos2(left, foot_y), Align2::LEFT_CENTER, tr("Empty after"), FontId::proportional(12.0), theme::text_2());
    let label_w = p.layout_no_wrap(tr("Empty after").to_string(), FontId::proportional(12.0), theme::text()).size().x;
    let keep_labels = [tr("7 days"), tr("30 days"), tr("Never")];
    let keep_w: f32 = keep_labels.iter().map(|l| p.layout_no_wrap(l.to_string(), FontId::proportional(12.0), theme::text()).size().x + 18.0).sum::<f32>() + 10.0;
    let keep_row = Rect::from_min_max(pos2(left + label_w + 10.0, foot_y - 14.0), pos2(left + label_w + 10.0 + keep_w, foot_y + 14.0));
    let keep_sel = KEEP_DAYS.iter().position(|d| *d == settings.trash_days).unwrap_or(1);
    if let Some(i) = segment(ui, p, keep_row, "bin_keep", &keep_labels, keep_sel, true) {
        settings.trash_days = KEEP_DAYS[i];
        out.settings_changed = true;
    }
    p.text(pos2(right, foot_y), Align2::RIGHT_CENTER, tr("Space comes back once a video is emptied"), FontId::proportional(11.0), theme::text_3());

    (tools_y, foot_y)
}

struct RowInput {
    clicked: Option<(i64, egui::Modifiers, bool)>,
    row_action: Option<(i64, bool)>,
}

fn draw_entry(ui: &egui::Ui, p: &egui::Painter, thumbs: &mut Thumbs, gone: &HashSet<String>, e: &Entry, r: Rect, rc: &Columns) {
    // Thumbnail, with the length on it.
    let t = Rect::from_min_size(pos2(rc.name_left, r.center().y - THUMB.y / 2.0), THUMB);
    if let Some(path) = &e.thumb {
        thumbs.request(ui.ctx(), e.id, path);
    }
    if let Some(texture) = thumbs.use_thumb(e.id) {
        p.image(texture, t, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        p.rect_filled(t, 5.0, theme::surface());
    }
    if e.duration > 0.0 {
        let d = duration_text(e.duration);
        let g = p.layout_no_wrap(d, FontId::monospace(9.0), Color32::WHITE);
        let b = Rect::from_min_size(pos2(t.right() - g.size().x - 6.0, t.bottom() - g.size().y - 3.0), g.size() + vec2(4.0, 1.0));
        p.rect_filled(b, 3.0, Color32::from_black_alpha(160));
        p.galley(b.min + vec2(2.0, 0.5), g, Color32::WHITE);
    }

    // Name and where it came from.
    let text_left = t.right() + 10.0;
    let text_w = (rc.size_right - 74.0 - text_left).max(40.0);
    let name = crate::library_ui::elide(p, &e.name(), FontId::proportional(12.5), text_w);
    p.text(pos2(text_left, r.center().y - 8.0), Align2::LEFT_CENTER, name, FontId::proportional(12.5), theme::text());
    let folder = e.folder();
    let (folder, color) = if gone.contains(&folder) {
        (tf("{} · folder is gone, restoring makes it again", &[&folder]), ORANGE)
    } else {
        (folder, theme::text_3())
    };
    let folder = crate::library_ui::elide(p, &folder, FontId::proportional(10.5), text_w);
    p.text(pos2(text_left, r.center().y + 9.0), Align2::LEFT_CENTER, folder, FontId::proportional(10.5), color);

}

fn draw_rows(ui: &mut egui::Ui, st: &mut BinState, body: Rect, visible: &[Entry], settings: &Settings) -> RowInput {
    let selecting = !st.selected.is_empty();
    let mut clicked: Option<(i64, egui::Modifiers, bool)> = None;
    let mut row_action: Option<(i64, bool)> = None;
    st.thumbs.receive(ui.ctx(), |id, path| {
        st.entries.iter().any(|e| e.id == id && e.thumb.as_deref() == Some(path))
    });
    let now_secs = crate::history::now_secs();
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        egui::ScrollArea::vertical()
            .id_salt("bin_rows")
            .auto_shrink(false)
            .show(ui, |ui| {
                let extra = if selecting { 52.0 } else { 0.0 };
                let (canvas, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H * visible.len() as f32 + extra), Sense::hover());
                let clip = ui.clip_rect();
                let p = &ui.painter().clone();
                let start = ((clip.top() - canvas.top()) / ROW_H).floor().max(0.0) as usize;
                let end = ((clip.bottom() - canvas.top()) / ROW_H).ceil().max(0.0) as usize;
                for (i, e) in visible.iter().enumerate().take(end).skip(start) {
                    let r = Rect::from_min_size(pos2(canvas.left(), canvas.top() + i as f32 * ROW_H), vec2(canvas.width(), ROW_H));
                    if !clip.intersects(r) {
                        continue;
                    }
                    let resp = ui.interact(r, ui.scope_id().with(("bin_row", e.id)), Sense::click());
                    let on = st.selected.contains(&e.id);
                    if on {
                        p.rect_filled(r, 0.0, theme::accent_alpha(40));
                    } else if resp.hovered() {
                        p.rect_filled(r, 0.0, theme::tint(10));
                    }
                    if i + 1 < visible.len() {
                        p.line_segment([pos2(r.left() + 12.0, r.bottom()), pos2(r.right() - 12.0, r.bottom())], Stroke::new(0.5, theme::line()));
                    }
                    let rc = Columns::new(r);
                    let check_clicked = checkbox(ui, p, rc.check(r), &format!("bin_check_{}", e.id), if on { Check::On } else { Check::Off });

                    draw_entry(ui, p, &mut st.thumbs, &st.folders.gone, e, r, &rc);
                    let hovered = resp.hovered() || ui.rect_contains_pointer(r);
                    if hovered && !selecting {
                        // Row actions replace the numbers while hovered.
                        let mut bx = r.right() - 10.0;
                        if button(ui, p, &mut bx, r.center().y, &format!("bin_del_{}", e.id), tr("Delete permanently"), Style::DangerOutline, true) {
                            row_action = Some((e.id, false));
                        }
                        if button(ui, p, &mut bx, r.center().y, &format!("bin_restore_{}", e.id), tr("Restore"), Style::Primary, true) {
                            row_action = Some((e.id, true));
                        }
                    } else {
                        let nf = FontId::proportional(11.5);
                        p.text(pos2(rc.size_right, r.center().y), Align2::RIGHT_CENTER, size_text(e.size), nf.clone(), theme::text_2());
                        p.text(pos2(rc.when_right, r.center().y), Align2::RIGHT_CENTER, ago_text(now_secs - e.deleted_at), nf.clone(), theme::text_2());
                        let (left_text, left_color) = if settings.trash_days == 0 || !e.verified {
                            ("—".to_string(), theme::text_3())
                        } else {
                            let since = e.deleted_at.max(e.recovered_at.unwrap_or_default());
                            let left = (i64::from(settings.trash_days) * 86_400 - (now_secs - since)).max(0);
                            let days = (left + 86_399) / 86_400;
                            let text = if days <= 1 { tr("Today").to_string() } else { tf("{} days", &[&days]) };
                            (text, if days <= 3 { ORANGE } else { theme::text_3() })
                        };
                        p.text(pos2(rc.left_right, r.center().y), Align2::RIGHT_CENTER, left_text, FontId::proportional(11.0), left_color);
                    }
                    if check_clicked {
                        clicked = Some((e.id, egui::Modifiers::NONE, true));
                    } else if resp.clicked() {
                        clicked = Some((e.id, ui.input(|i| i.modifiers), false));
                    }
                }
            });
    });
    st.thumbs.evict_thumbs();

    RowInput { clicked, row_action }
}

#[allow(clippy::too_many_arguments)]
fn apply_actions(
    ui: &mut egui::Ui, p: &egui::Painter, panel: Rect, list: Rect, st: &mut BinState,
    now: f64, visible: &[Entry], input: RowInput,
) {
    let RowInput { clicked, row_action } = if st.confirm.is_some() {
        RowInput { clicked: None, row_action: None }
    } else { input };
    let selecting = !st.selected.is_empty();
    if let Some((id, restore)) = row_action {
        if restore {
            st.start_batch(ui.ctx(), vec![id], Operation::Restore, now);
        } else {
            st.confirm_purge(HashSet::from([id]));
        }
    } else if let Some((id, mods, from_box)) = clicked {
        let ids: Vec<i64> = visible.iter().map(|e| e.id).collect();
        if mods.shift && let Some(anchor) = st.anchor
            && let (Some(a), Some(b)) = (ids.iter().position(|x| *x == anchor), ids.iter().position(|x| *x == id)) {
                let (a, b) = (a.min(b), a.max(b));
                st.selected.extend(&ids[a..=b]);
            } else if from_box || mods.command || selecting {
                if !st.selected.remove(&id) {
                    st.selected.insert(id);
                }
            } else {
                st.selected = HashSet::from([id]);
            }
        st.anchor = Some(id);
    }

    // Keys: ⌘A selects what's shown, Delete deletes the selection.
    if st.confirm.is_none() && !ui.ctx().egui_wants_keyboard_input() {
        let (all, delete) = ui.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::A), i.key_pressed(egui::Key::Delete) || (i.modifiers.command && i.key_pressed(egui::Key::Backspace))));
        if all {
            st.selected.extend(visible.iter().map(|e| e.id));
        }
        if delete && !st.selected.is_empty() {
            st.confirm_purge(st.selected.clone());
        }
    }

    // Selection bar.
    if !st.selected.is_empty() {
        let bar = Rect::from_min_max(pos2(list.left() + 8.0, list.bottom() - 52.0), pos2(list.right() - 8.0, list.bottom() - 8.0));
        let _block = ui.interact(bar, ui.scope_id().with("bin_selbar"), Sense::click());
        p.rect_filled(bar, 12.0, theme::surface());
        p.rect_stroke(bar, 12.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
        let size: i64 = st.entries.iter().filter(|e| st.selected.contains(&e.id)).map(|e| e.size).sum();
        let text = tf("{} selected · {}", &[&st.selected.len(), &size_text(size)]);
        p.text(pos2(bar.left() + 14.0, bar.center().y), Align2::LEFT_CENTER, text, FontId::proportional(12.5), theme::text());
        let mut bx = bar.right() - 8.0;
        let ok = st.confirm.is_none();
        if button(ui, p, &mut bx, bar.center().y, "bin_sel_none", tr("Deselect"), Style::Plain, ok) {
            st.selected.clear();
        }
        if button(ui, p, &mut bx, bar.center().y, "bin_sel_delete", tr("Delete permanently"), Style::Danger, ok) {
            st.confirm_purge(st.selected.clone());
        }
        if button(ui, p, &mut bx, bar.center().y, "bin_sel_restore", tr("Restore"), Style::Primary, ok) {
            let ids: Vec<i64> = st.selected.iter().copied().collect();
            st.start_batch(ui.ctx(), ids, Operation::Restore, now);
        }
    }

    draw_note(p, st, list, now, ui.ctx());

    // Confirmation over the whole page.
    if let Some(Confirm::Purge(ids, size, skipped)) = &st.confirm {
        let size = *size;
        let everything = ids.len() == st.entries.len() && ids.len() > 1;
        let title = if everything {
            tf("Empty the recycle bin ({} videos)?", &[&ids.len()])
        } else {
            tf("Delete {} videos for good?", &[&ids.len()])
        };
        let mut desc = tf("{} in all. The files are deleted from the disk, with their tags and favorites. This can't be undone.", &[&size_text(size)]);
        if *skipped > 0 {
            desc.push(' ');
            desc.push_str(&tf("{} unverified items will be kept.", &[skipped]));
        }
        match confirm_dialog(ui, p, panel, &title, &desc) {
            Some(true) => {
                let Some(Confirm::Purge(ids, _, _)) = st.confirm.take() else { return };
                st.start_batch(ui.ctx(), ids, Operation::Purge, now);
            }
            Some(false) => st.confirm = None,
            None => {}
        }
    }
}

/// Where each column of a row (or the header) sits.
struct Columns {
    left: f32,
    name_left: f32,
    size_right: f32,
    when_right: f32,
    left_right: f32,
}

impl Columns {
    fn new(r: Rect) -> Self {
        let right = r.right() - 12.0;
        Self {
            left: r.left() + 10.0,
            name_left: r.left() + 36.0,
            left_right: right,
            when_right: right - 62.0,
            size_right: right - 140.0,
        }
    }

    fn check(&self, r: Rect) -> Rect {
        Rect::from_center_size(pos2(self.left + 9.0, r.center().y), vec2(14.0, 14.0))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Off,
    On,
    Mixed,
}

fn checkbox(ui: &mut egui::Ui, p: &egui::Painter, r: Rect, id: &str, state: Check) -> bool {
    let resp = ui.interact(r.expand(5.0), ui.scope_id().with(id), Sense::click());
    match state {
        Check::Off => {
            p.rect_stroke(r, 4.0, Stroke::new(1.0, if resp.hovered() { ACCENT } else { theme::text_3() }), StrokeKind::Inside);
        }
        Check::On | Check::Mixed => {
            p.rect_filled(r, 4.0, ACCENT);
            let st = Stroke::new(1.6, Color32::WHITE);
            let c = r.center();
            if state == Check::On {
                p.line_segment([c + vec2(-3.5, 0.0), c + vec2(-1.0, 2.6)], st);
                p.line_segment([c + vec2(-1.0, 2.6), c + vec2(3.6, -2.6)], st);
            } else {
                p.line_segment([c + vec2(-3.5, 0.0), c + vec2(3.5, 0.0)], st);
            }
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

#[derive(Clone, Copy)]
enum Style {
    Plain,
    Primary,
    Danger,
    DangerOutline,
}

/// A small button ending at `x` (right-aligned), centered on `y`; moves `x`
/// to the left of it for the next one.
#[allow(clippy::too_many_arguments)]
fn button(ui: &mut egui::Ui, p: &egui::Painter, x: &mut f32, y: f32, id: &str, label: &str, style: Style, enabled: bool) -> bool {
    let font = FontId::proportional(12.0);
    let w = p.layout_no_wrap(label.to_string(), font.clone(), theme::text()).size().x + 22.0;
    let r = Rect::from_min_max(pos2(*x - w, y - 13.0), pos2(*x, y + 13.0));
    *x = r.left() - 8.0;
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let hot = enabled && resp.hovered();
    let a = if enabled { 1.0 } else { 0.4 };
    let (fill, stroke, text) = match style {
        Style::Plain => (if hot { theme::tint(18) } else { theme::surface() }, theme::line(), theme::text()),
        Style::Primary => (if hot { ACCENT.lerp_to_gamma(Color32::WHITE, 0.12) } else { ACCENT }, ACCENT, Color32::WHITE),
        Style::Danger => (if hot { DANGER.lerp_to_gamma(Color32::WHITE, 0.12) } else { DANGER }, DANGER, Color32::WHITE),
        Style::DangerOutline => (if hot { DANGER.gamma_multiply(0.12) } else { Color32::TRANSPARENT }, if hot { DANGER } else { theme::line() }, DANGER),
    };
    p.rect_filled(r, 7.0, fill.gamma_multiply(a));
    p.rect_stroke(r, 7.0, Stroke::new(0.5, stroke.gamma_multiply(a)), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, label, font, text.gamma_multiply(a));
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

/// A short result message above the bottom of the list.
fn draw_note(p: &egui::Painter, st: &mut BinState, list: Rect, now: f64, ctx: &egui::Context) {
    let Some((text, at)) = &st.note else { return };
    let age = now - at;
    if age > 2.6 {
        st.note = None;
        return;
    }
    ctx.request_repaint_after_secs(0.1);
    let a = ((2.6 - age) / 0.25).min(1.0) as f32;
    let g = p.layout_no_wrap(text.clone(), FontId::proportional(12.0), theme::text());
    let lift = if st.selected.is_empty() { 14.0 } else { 66.0 };
    let r = Rect::from_center_size(pos2(list.center().x, list.bottom() - lift - g.size().y / 2.0 - 8.0), g.size() + vec2(28.0, 16.0));
    p.rect_filled(r, 10.0, theme::surface().gamma_multiply(a));
    p.rect_stroke(r, 10.0, Stroke::new(0.5, theme::line().gamma_multiply(a)), StrokeKind::Inside);
    p.galley(r.min + vec2(14.0, 8.0), g, theme::text().gamma_multiply(a));
}

/// Returns Some(true) to go ahead, Some(false) to cancel.
fn confirm_dialog(ui: &mut egui::Ui, p: &egui::Painter, panel: Rect, title: &str, desc: &str) -> Option<bool> {
    let _block = ui.interact(panel, ui.scope_id().with("bin_confirm_scrim"), Sense::click());
    p.rect_filled(panel, 18.0, theme::scrim(110));
    let w = 330.0;
    let desc_galley = p.layout(desc.to_string(), FontId::proportional(12.0), theme::text_2(), w - 36.0);
    let h = 18.0 + 20.0 + 8.0 + desc_galley.size().y + 18.0 + 28.0 + 16.0;
    let d = Rect::from_center_size(panel.center(), vec2(w, h));
    p.rect_filled(d, 14.0, theme::surface());
    p.rect_stroke(d, 14.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
    p.text(pos2(d.left() + 18.0, d.top() + 28.0), Align2::LEFT_CENTER, title, FontId::proportional(14.0), theme::text());
    p.galley(pos2(d.left() + 18.0, d.top() + 46.0), desc_galley, theme::text_2());
    let mut x = d.right() - 16.0;
    let y = d.bottom() - 30.0;
    if button(ui, p, &mut x, y, "bin_confirm_yes", tr("Delete permanently"), Style::Danger, true) {
        return Some(true);
    }
    if button(ui, p, &mut x, y, "bin_confirm_no", tr("Cancel"), Style::Plain, true) {
        return Some(false);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_that_are_gone_are_found_on_a_thread() {
        let dir = crate::test_dir::TestDir::new("bin-folders");
        let entry = |id, folder: &str| Entry {
            id, original: dir.join(folder).join("a.mp4").to_string_lossy().into_owned(), stored: String::new(), size: 1,
            duration: 0.0, thumb: None, deleted_at: 0, recovered_at: None, verified: true,
        };
        std::fs::create_dir(dir.join("here")).unwrap();
        let entries = [entry(1, "here"), entry(2, "gone")];
        let ctx = egui::Context::default();
        let mut folders = Folders::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        folders.check(&ctx, &entries, 0.0);
        while folders.rx.is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
            folders.check(&ctx, &entries, 1.0);
        }
        assert_eq!(folders.gone, HashSet::from([entries[1].folder()]));
        // Not again until it's due.
        folders.check(&ctx, &entries, 2.0);
        assert!(folders.rx.is_none());
        folders.check(&ctx, &entries, FOLDERS_SECS + 1.0);
        assert!(folders.rx.is_some());
    }

    #[test]
    fn filters_clear_hidden_selections_and_confirm_only_visible_bytes() {
        let mut state = BinState::default();
        for id in 1..=3 {
            state.entries.push(Entry {
                id, original: format!("video{id}"), stored: String::new(), size: id * 100,
                duration: 0.0, thumb: None, deleted_at: 0, recovered_at: None, verified: true,
            });
            state.selected.insert(id);
        }
        state.anchor = Some(1);
        state.query = "video2".into();
        assert_eq!(state.visible().len(), 1);
        assert_eq!(state.anchor, None);
        assert_eq!(state.selected, HashSet::from([2]));
        state.confirm_purge(state.selected.clone());
        let Some(Confirm::Purge(ids, size, 0)) = state.confirm else { panic!() };
        assert_eq!(ids, [2]);
        assert_eq!(size, 200);
    }
}
