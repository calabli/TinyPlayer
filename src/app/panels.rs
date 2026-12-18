//! The quick settings panel and the settings window, and what they ask for.

use super::*;

#[derive(Default)]
pub(super) struct SettingsOverlay {
    pub(super) open: bool,
    pub(super) stats: Option<(i64, i64)>,
    pub(super) panel: PanelState,
}

impl App {
    pub(super) fn draw_overlays(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        if self.settings_overlay.open {
            self.show_settings(ui, full);
        } else {
            self.settings_overlay.stats = None;
        }

        self.lock_dialogs(&ctx, ui.scope_id().with("lock_dialog"));

        if self.update_dialog_visible() {
            self.draw_update_dialog(ui, full);
        }
    }

    /// The quick settings panel above the control bar.
    pub(super) fn show_quick_panel(&mut self, ui: &mut egui::Ui, stage: Rect, now: f64) {
        let ctx = ui.ctx().clone();
        if self.quick.open
            && let Some(player) = &self.player {
                self.quick.vr = self.vr.format;
                self.quick.fov = self.vr.look.fov_degrees();
                self.quick.sleep = self.sleep.mode();
                self.quick.sleep_left = self.sleep.left(std::time::Instant::now());
                let act = self.quick.show(ui, stage, BAR_H, player, &mut self.tracker.settings, self.now.view);
                if act.settings_changed {
                    self.tracker.save_settings();
                    player.apply_settings(&self.tracker.settings);
                }
                if act.load_subtitle
                    && let Some(file) = rfd::FileDialog::new()
                        .set_title(tr("Load subtitle file"))
                        .add_filter(tr("Subtitles"), playlist::SUBTITLE_EXTS)
                        .pick_file()
                    {
                        let f = file.to_string_lossy().into_owned();
                        let _ = player.mpv.command(&["sub-add", &f, "select"]);
                        self.osd = Some(("SUBTITLE  LOADED".into(), now, OSD_SECS));
                    }
                if act.more_settings {
                    self.settings_overlay.open = true;
                }
                if let Some(mode) = act.sleep {
                    self.sleep.set(mode, std::time::Instant::now());
                }
                if act.crop_changed {
                    self.apply_crop(&ctx);
                }
                if let Some(d) = act.zoom {
                    self.zoom_view(&ctx, d, false);
                }
                if act.view_reset {
                    self.reset_view(&ctx, false);
                }
                if let Some(format) = act.vr {
                    self.set_vr(&ctx, format, true);
                }
            }
    }

    pub(super) fn set_incognito(&mut self, incognito: bool) {
        self.tracker.set_incognito(incognito);
        self.multi.set_incognito(incognito);
    }

    /// The settings window, and what its buttons ask for.
    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let stats = *self.settings_overlay.stats.get_or_insert_with(|| self.tracker.stats());
        let before = self.tracker.settings.clone();
        let update_status = self.updates.checker.status_text();
        let devices = self.audio.volumes.rows();
        let mut incognito = self.tracker.incognito;
        let act = settings_panel::show(
            ui,
            full,
            &mut self.settings_overlay.panel,
            &mut self.tracker.settings,
            &mut incognito,
            stats,
            self.tracker.store.as_ref(),
            &update_status,
            &devices,
            self.lock.password.is_some(),
            self.library.lib(),
        );
        if act.library_changed {
            self.recent_dirty = true;
            self.library.mark_dirty();
        }
        self.set_incognito(incognito);
        if act.toggle_lock {
            self.lock.dialog = Some(if self.lock.password.is_some() {
                LockDialog::Disable { password: String::new(), error: false }
            } else {
                LockDialog::Set { first: String::new(), second: String::new(), error: None }
            });
        }
        if act.clear_library {
            self.lock.dialog = Some(LockDialog::Clear { password: String::new(), error: false });
        }
        if let Some((id, volume)) = act.device_volume {
            self.set_device_volume(&ctx, &id, volume);
        }
        if let Some(id) = act.forget_device
            && self.audio.volumes.forget(&id)
                && let Some(store) = &self.tracker.store {
                    store.remove_device_volume(&id);
                }
        if act.check_update {
            self.updates.check_manual = true;
            self.updates.checker.check(&ctx);
        }
        if act.settings_changed && self.tracker.settings != before {
            self.tracker.save_settings();
            crate::i18n::set_language(&self.tracker.settings.language);
            self.sync_playlist_settings();
            if let Some(p) = &self.player {
                p.apply_settings(&self.tracker.settings);
            }
        }
        if act.clear_history {
            if let Some(st) = &self.tracker.store {
                st.clear_history();
            }
            self.settings_overlay.stats = None;
            self.recent_dirty = true;
            self.show_osd(&ctx, "HISTORY  CLEARED");
        }
        if act.clear_stats {
            if let Some(st) = &self.tracker.store {
                st.clear_play_stats();
            }
            self.settings_overlay.stats = None;
            self.show_osd(&ctx, "PLAY STATS  CLEARED");
        }
        if act.close {
            self.settings_overlay.open = false;
            self.settings_overlay.stats = None;
        }
    }
}
