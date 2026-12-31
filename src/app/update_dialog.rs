//! The update check that runs by itself, and the dialog that offers a new version.

use super::*;

/// Checking for, and offering, a new version.
pub(super) struct Updates {
    pub(super) checker: Updater,
    /// Show the update dialog at the next quiet moment.
    pub(super) dialog: bool,
    /// The check that runs by itself at startup has been considered.
    pub(super) check_done: bool,
    /// The viewer asked for this check, so a skipped version still shows.
    pub(super) check_manual: bool,
}

impl Updates {
    fn visible(&self, media_open: bool, settings_open: bool) -> bool {
        self.dialog && (settings_open || !media_open)
    }
}

pub(super) enum UpdateAction {
    Download,
    Later,
    Skip(String),
    Cancel,
    Restart,
    Close,
}

impl App {
    pub(super) fn update_dialog_visible(&self) -> bool {
        let media_open = self.player.as_ref().is_some_and(|player| {
            !player.state.idle || (self.multi.on && self.multi.video_count(player) > 0)
        });
        self.updates.visible(media_open, self.settings_overlay.open)
    }

    pub(super) fn auto_update_check(&mut self, ctx: &egui::Context, now: f64) {
        if self.updates.check_done {
            return;
        }
        if now < UPDATE_CHECK_DELAY_SECS {
            // An idle window draws no frames, so ask for the one that does this.
            ctx.request_repaint_after_secs((UPDATE_CHECK_DELAY_SECS - now) as f32);
            return;
        }
        self.updates.check_done = true;
        let settings = &self.tracker.settings;
        if !settings.auto_update || self.tracker.incognito {
            return;
        }
        let last = self.tracker.store.as_ref().and_then(|s| s.get_value("update_checked_at"));
        let last: i64 = last.and_then(|v| v.parse().ok()).unwrap_or(0);
        if crate::history::now_secs() - last >= update::CHECK_EVERY_SECS {
            self.updates.checker.check(ctx);
        }
    }

    pub(super) fn on_update_event(&mut self, ctx: &egui::Context, event: PollResult) {
        match event {
            PollResult::CheckFinished(found) => {
                let manual = std::mem::take(&mut self.updates.check_manual);
                let store = self.tracker.store.as_ref();
                if let Some(store) = store {
                    store.set_value("update_checked_at", &crate::history::now_secs().to_string());
                }
                let Some(version) = found else { return };
                let skipped = store.and_then(|s| s.get_value("update_skipped")).as_deref() == Some(version.as_str());
                if manual {
                    self.updates.dialog = true;
                } else if skipped {
                    self.updates.checker.dismiss();
                } else if self.tracker.settings.auto_download && update::can_update() {
                    self.updates.checker.start_download(ctx);
                } else {
                    self.updates.dialog = true;
                }
            }
            // Not recorded, so the next start checks again.
            PollResult::CheckFailed => self.updates.check_manual = false,
            PollResult::Ready => {
                // Applies even if the viewer never answers the dialog.
                self.updates.checker.install_on_exit = true;
                self.updates.dialog = true;
            }
            // A background download stays quiet: the next check tries again.
            PollResult::Failed => {}
        }
    }

    pub(super) fn restart_to_update(&mut self, ctx: &egui::Context) {
        let Some(prepared) = self.updates.checker.take_prepared() else { return };
        if update::install(&prepared, true) {
            // The new version opens it again and goes on from here.
            if let Some(p) = self.player.as_ref().filter(|p| !p.state.idle && !self.multi.on) {
                self.tracker.reopen_after_update(&p.state.path);
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            // The dialog stays open to try again, or quitting does.
            self.updates.checker.put_back(prepared);
            self.show_osd(ctx, tr("Couldn't install the update"));
        }
    }

    /// The usual update steps, in a dialog over everything else.
    pub(super) fn draw_update_dialog(&mut self, ui: &mut egui::Ui, full: Rect) {
        let ctx = ui.ctx().clone();
        let Some(dialog) = self.updates.checker.dialog() else {
            self.updates.dialog = false;
            return;
        };
        let progress = match &dialog {
            Dialog::Downloading { progress, .. } => Some(progress.fraction()),
            _ => None,
        };
        let (title, body, buttons): (String, String, Vec<(&str, UpdateAction)>) = match dialog {
            Dialog::Available { version, notes, can_update } => {
                let title = tf("Version {} is available", &[&version]);
                let current = tf("Version {}", &[&update::CURRENT_VERSION]);
                let body = if notes.is_empty() { current } else { format!("{current}\n\n{notes}") };
                if can_update {
                    let buttons = vec![
                        (tr("Update now"), UpdateAction::Download),
                        (tr("Remind me later"), UpdateAction::Later),
                        (tr("Skip this version"), UpdateAction::Skip(version.to_string())),
                    ];
                    (title, body, buttons)
                } else {
                    let body = format!("{body}\n\n{}", tr("This copy can't update itself. Please download the new package"));
                    (title, body, vec![(tr("OK"), UpdateAction::Later)])
                }
            }
            Dialog::Downloading { version, progress } => {
                (tf("Downloading {}", &[&version]), progress.description(), vec![(tr("Cancel"), UpdateAction::Cancel)])
            }
            Dialog::Preparing { version } => (
                tf("Preparing update {}", &[&version]),
                tr("Verifying and preparing the downloaded update").to_owned(),
                Vec::new(),
            ),
            Dialog::Ready { version } => {
                let buttons = vec![(tr("Restart now"), UpdateAction::Restart), (tr("Later"), UpdateAction::Close)];
                (tf("Version {} is ready", &[&version]), tr("Restart to finish updating. If you choose later, it installs when you quit.").to_string(), buttons)
            }
            Dialog::Failed { reason } => {
                let buttons = vec![(tr("Retry"), UpdateAction::Download), (tr("OK"), UpdateAction::Later)];
                (tr("Update failed").to_string(), tr(reason).to_string(), buttons)
            }
        };
        let p = ui.painter().clone();
        let w = 420.0_f32.min(full.width() - 32.0);
        let wrap = w - 48.0;
        let title_g = p.layout(title, FontId::proportional(16.0), theme::text(), wrap);
        let body_g = p.layout(body, FontId::proportional(13.0), theme::text_2(), wrap);
        let extra = if progress.is_some() { 22.0 } else { 0.0 };
        let h = 24.0 + title_g.size().y + 12.0 + body_g.size().y + extra + 20.0 + 32.0 + 20.0;
        let panel = Rect::from_center_size(full.center(), vec2(w, h.min(full.height() - 32.0)));
        p.rect_filled(full, 0.0, theme::scrim(150));
        let _blocker = ui.interact(full, ui.scope_id().with("update_blocker"), Sense::click_and_drag());
        p.rect_filled(panel, 10.0, theme::panel());
        p.rect_stroke(panel, 10.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);
        let mut y = panel.top() + 24.0;
        let left = panel.left() + 24.0;
        let title_h = title_g.size().y;
        p.galley(pos2(left, y), title_g, theme::text());
        y += title_h + 12.0;
        let body_h = body_g.size().y;
        p.galley(pos2(left, y), body_g, theme::text_2());
        y += body_h;
        if let Some(f) = progress {
            y += 12.0;
            let track = Rect::from_min_size(pos2(left, y), vec2(wrap, 6.0));
            p.rect_filled(track, 3.0, theme::tint(30));
            p.rect_filled(Rect::from_min_size(track.min, vec2(wrap * f, 6.0)), 3.0, ACCENT);
            ctx.request_repaint_after_secs(0.2);
        }

        let mut action = None;
        let mut right = panel.right() - 24.0;
        let cy = panel.bottom() - 36.0;
        for (i, (label, act)) in buttons.into_iter().enumerate() {
            let primary = i == 0;
            let color = if primary { Color32::WHITE } else { theme::text() };
            let g = p.layout_no_wrap(label.to_string(), FontId::proportional(13.0), color);
            let bw = (g.size().x + 28.0).max(72.0);
            let r = Rect::from_center_size(pos2(right - bw / 2.0, cy), vec2(bw, 32.0));
            let resp = ui.interact(r, ui.scope_id().with(("update_btn", i)), Sense::click());
            if primary {
                p.rect_filled(r, 6.0, if resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.15) } else { ACCENT });
            } else {
                p.rect_stroke(r, 6.0, Stroke::new(1.0, if resp.hovered() { ACCENT } else { theme::line() }), StrokeKind::Inside);
            }
            p.galley(r.center() - g.size() / 2.0, g, color);
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                action = Some(act);
            }
            right = r.left() - 10.0;
        }

        match action {
            Some(UpdateAction::Download) => self.updates.checker.start_download(&ctx),
            Some(UpdateAction::Later) => {
                self.updates.checker.dismiss();
                self.updates.dialog = false;
            }
            Some(UpdateAction::Skip(version)) => {
                if let Some(store) = &self.tracker.store {
                    store.set_value("update_skipped", &version);
                }
                self.updates.checker.dismiss();
                self.updates.dialog = false;
            }
            Some(UpdateAction::Cancel) => {
                self.updates.checker.cancel_download();
                self.updates.dialog = false;
            }
            Some(UpdateAction::Restart) => self.restart_to_update(&ctx),
            Some(UpdateAction::Close) => self.updates.dialog = false,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_waits_while_any_video_is_open() {
        let updates = Updates {
            checker: Updater::new(), dialog: true, check_done: true, check_manual: false,
        };
        assert!(!updates.visible(true, false));
        assert!(updates.visible(false, false));
        assert!(updates.visible(true, true));
    }
}
