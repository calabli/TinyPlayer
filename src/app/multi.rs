//! Multi-view: its frame, and moving videos between slots and the main player.

use super::*;

impl App {
    /// Multi-view draws its own bar and slots, and reports what was clicked.
    pub(super) fn show_multi(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame, stage: Rect, main_texture: Option<egui::TextureId>, frameless: bool) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let chrome = now - self.last_activity < HIDE_AFTER;
        if chrome {
            ctx.request_repaint_after_secs((HIDE_AFTER - (now - self.last_activity)).max(0.05) as f32);
        }
        // The add-video menu lists the first few; a long playlist isn't copied each frame.
        let items: Vec<(String, String)> =
            self.playlist.items.iter().take(multiview::MENU_ITEMS).map(|i| (i.title.clone(), i.path.clone())).collect();
        let gpa = self.get_proc_address.clone();
        // Files being dragged in: show which slot they'll replace.
        self.multi.drop_at = if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            ctx.request_repaint_after_secs(0.05);
            float_window::pointer_in_window(&ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()))
        } else {
            None
        };
        let acts = match &self.player {
            Some(main) => self.multi.show(ui, frame, gpa.as_ref(), stage, main, main_texture, &items, chrome, frameless),
            None => multiview::Actions::default(),
        };
        if let Some(slot) = acts.open_file_for
            && let Some(file) = rfd::FileDialog::new()
                .add_filter(tr("Media files"), playlist::MEDIA_EXTS)
                .pick_file()
            {
                self.load_into_slot(&ctx, slot, file.to_string_lossy().into_owned());
            }
        if let Some((slot, path)) = acts.load {
            self.load_into_slot(&ctx, slot, path);
        }
        if let Some(text) = acts.osd {
            self.show_osd(&ctx, text);
        }
        if acts.exit {
            self.exit_multi(&ctx);
        }
        if acts.back {
            self.multi.disable(self.player.as_ref());
            if let Some(p) = &self.player {
                p.stop();
            }
            self.open_library();
        }
    }

    /// Files dropped in multi-view: onto an extra slot (or an empty one)
    /// they play there; onto the main slot they replace the main video.
    pub(super) fn drop_into_multi(&mut self, ctx: &egui::Context, files: Vec<String>) {
        let pos = float_window::pointer_in_window(ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()));
        let target = pos.and_then(|q| self.multi.slot_at(q)).or_else(|| {
            self.multi.layout.leaves().into_iter().find(|(_, c)| *c == crate::split_layout::Content::Empty)
        });
        let Some((slot, _)) = target else {
            self.pending_open.extend(files);
            return;
        };
        let Some(first) = files.into_iter().next() else { return };
        self.load_into_slot(ctx, slot, first);
    }

    /// Turning multi-view off. With one video left it plays on as a single
    /// video, from where it was; with several, they have to be closed first.
    pub(super) fn exit_multi(&mut self, ctx: &egui::Context) {
        let Some(main) = &self.player else { return };
        match self.multi.exit_plan(main) {
            multiview::Exit::Blocked => {
                self.show_osd(ctx, tr("Several videos are playing. Close the others first; multi-view turns off with one left"));
            }
            multiview::Exit::Main => self.multi.disable(Some(main)),
            multiview::Exit::Pane { path, position, paused } => {
                self.multi.disable(Some(main));
                self.next_start = Some(NextStart::new(path.clone(), StartFrom::TakeOver { position, paused }));
                self.pending_open.push(path);
            }
        }
    }

    pub(super) fn load_into_slot(&mut self, ctx: &egui::Context, slot: u32, path: String) {
        let settings = self.tracker.settings.clone();
        match self.multi.load(slot, &path, ctx, &settings, self.tracker.incognito) {
            Ok(true) => {}
            Ok(false) => self.pending_open.push(path),
            Err(e) => self.show_osd(ctx, tf("Couldn't open: {}", &[&e])),
        }
    }
}
