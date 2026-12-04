//! Keyboard, mouse wheel, clicks on the video, and media keys.

use super::*;

impl App {
    pub(super) fn handle_input(&mut self, ctx: &egui::Context) {
        let Some(player) = &self.player else { return };
        let (dropped, keys, cmd, shift, scroll, moved) = ctx.input(|i| {
            let dropped: Vec<String> = i
                .raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_string_lossy().into_owned())
                .filter(|p| !p.is_empty())
                .collect();
            let mut keys: Vec<Key> = Vec::new();
            let mut scroll = 0.0f32;
            for e in &i.events {
                match e {
                    egui::Event::Key { key, pressed: true, .. } => keys.push(*key),
                    egui::Event::MouseWheel { delta, .. } => scroll += delta.y,
                    _ => {}
                }
            }
            (dropped, keys, i.modifiers.command, i.modifiers.shift, scroll, i.pointer.delta() != egui::Vec2::ZERO)
        });

        let now = ctx.input(|i| i.time);
        if moved || !keys.is_empty() || scroll != 0.0 {
            self.last_activity = now;
        }
        if self.multi.on && !dropped.is_empty() {
            // Handled in flush_open, where `self` isn't borrowed.
            self.multi_drop.extend(dropped);
        } else {
            self.pending_open.extend(dropped);
        }
        if ctx.egui_wants_keyboard_input() || self.updates.dialog || self.lock.dialog.is_some() {
            return;
        }
        if cmd && keys.contains(&Key::N) {
            if self.tracker.settings.multi_window {
                crate::single_instance::open_new_window(&[]);
            } else {
                self.show_osd(ctx, tr("Several windows are off. Turn them on in Settings → Interface"));
            }
            return;
        }
        // The settings overlay is modal: only its own shortcuts apply,
        // in multi-view too.
        if keys.contains(&Key::Comma) && cmd {
            self.settings_open = !self.settings_open;
            return;
        }
        if self.settings_open {
            if keys.contains(&Key::Escape) {
                self.settings_open = false;
            }
            return;
        }
        if cmd && shift && keys.contains(&Key::P) {
            let incognito = !self.tracker.incognito;
            self.set_incognito(incognito);
            self.show_osd(ctx, if incognito { tr("Private mode on") } else { tr("Private mode off") });
            return;
        }
        // In multi-view, keys (full screen too) go to the focused slot.
        if self.multi.on {
            let toggle_frameless = !cmd && keys.contains(&Key::H) && self.multi.video_count(player) > 0;
            let (message, exit_frameless) = self.multi.handle_keys(ctx, &keys, player, self.frameless);
            if let Some(text) = message {
                self.show_osd(ctx, text);
            }
            if exit_frameless {
                self.set_frameless(ctx, false);
            } else if toggle_frameless {
                self.set_frameless(ctx, !self.tracker.settings.frameless);
            }
            return;
        }

        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let s = player.state.clone();
        let mut osd: Option<String> = None;
        let mut open_dialog = false;
        let (mut want_next, mut want_prev, mut want_side) = (false, false, false);
        let mut want_fav = false;
        let mut want_reveal = false;
        let (mut want_ab, mut want_on_top, mut want_pip) = (false, false, false);
        let (mut want_bookmark, mut want_marks) = (false, false);
        let mut want_frameless: Option<bool> = None;
        let mut want_zoom: Option<f64> = None;
        let mut want_view_reset = false;
        let mut want_vr = false;
        let mut want_chapter: Option<bool> = None;


        for key in keys {
            if let Some((pos, _)) = self.resume_prompt {
                match key {
                    Key::Enter => {
                        player.seek_to(pos, true);
                        self.resume_prompt = None;
                        osd = Some(format!("RESUME  {}", fmt_time(pos)));
                        continue;
                    }
                    Key::Escape => {
                        self.resume_prompt = None;
                        continue;
                    }
                    _ => {}
                }
            }
            match key {
                Key::O if cmd => open_dialog = true,
                Key::D if cmd && !s.idle => want_fav = true,
                Key::E if cmd && !s.idle => want_reveal = true,
                Key::Home if !s.idle => {
                    player.seek_to(0.0, true);
                    self.resume_prompt = None;
                    osd = Some("SEEK  00:00".into());
                }
                Key::Space | Key::K if !cmd && !s.idle => {
                    player.toggle_pause();
                    osd = Some(if s.paused || s.eof { "PLAY".into() } else { "PAUSE".into() });
                }
                Key::ArrowLeft | Key::ArrowRight if shift && !s.idle => want_chapter = Some(key == Key::ArrowRight),
                Key::ArrowLeft | Key::ArrowRight if !s.idle => {
                    let step = if cmd { 60.0 } else { 5.0 };
                    let d = if key == Key::ArrowLeft { -step } else { step };
                    player.seek_by(d);
                    let target = (s.position + d).clamp(0.0, s.duration.max(0.0));
                    osd = Some(format!(
                        "{} {}s   {}",
                        if d < 0.0 { "<<" } else { ">>" },
                        step as i32,
                        fmt_time(target)
                    ));
                }
                Key::ArrowUp | Key::ArrowDown if !cmd && !s.idle => {
                    let v = s.volume + if key == Key::ArrowUp { 5.0 } else { -5.0 };
                    player.set_volume(v);
                    osd = Some(format!("VOLUME  {}%", v.clamp(0.0, 150.0).round()));
                }
                Key::M if !cmd && !s.idle => {
                    player.toggle_mute();
                    osd = Some(if s.muted { "UNMUTE".into() } else { "MUTE".into() });
                }
                Key::F | Key::Enter if !cmd && !self.pip.on && !s.idle => {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
                }
                Key::Escape if fullscreen && !self.quick.open => {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
                Key::Escape if self.pip.on => want_pip = true,
                Key::Escape if self.frameless && !self.quick.open => want_frameless = Some(false),
                Key::OpenBracket | Key::CloseBracket | Key::OpenCurlyBracket | Key::CloseCurlyBracket if !cmd && !s.idle => {
                    let dir = if matches!(key, Key::OpenBracket | Key::OpenCurlyBracket) { -1 } else { 1 };
                    let sp = if shift { player.nudge_speed(dir) } else { player.step_speed(dir) };
                    osd = Some(format!("SPEED  {}", fmt_speed(sp)));
                }
                Key::Comma | Key::Period if !cmd && !s.idle => {
                    let forward = key == Key::Period;
                    player.frame_step(forward);
                    osd = Some(if forward { tr("Next frame").into() } else { tr("Previous frame").into() });
                }
                Key::Equals | Key::Plus if !cmd && !s.idle => want_zoom = Some(ZOOM_STEP),
                Key::Minus if !cmd && !s.idle => want_zoom = Some(-ZOOM_STEP),
                Key::Num0 if !cmd && !s.idle => want_view_reset = true,
                Key::V if !cmd && !s.idle => want_vr = true,
                Key::B if cmd && !s.idle => want_bookmark = true,
                Key::B if !s.idle => want_ab = true,
                Key::G if !cmd && !s.idle && !self.pip.on => want_marks = true,
                Key::T if !cmd => want_on_top = true,
                Key::I if !cmd && !s.idle => want_pip = true,
                Key::H if !cmd && !s.idle && !self.pip.on => {
                    want_frameless = Some(!self.tracker.settings.frameless);
                }
                Key::Backspace if !cmd && !s.idle => {
                    player.set_speed(1.0);
                    osd = Some("SPEED  1.0×".into());
                }
                Key::C if !cmd && !s.idle => {
                    player.cycle_subtitles();
                    osd = Some("SUBTITLE  NEXT".into());
                }
                Key::PageDown | Key::N if !cmd && !s.idle => want_next = true,
                Key::PageUp | Key::P if !cmd && !s.idle => want_prev = true,
                Key::L if !cmd && !self.pip.on && !s.idle => want_side = true,
                Key::S if cmd && !s.idle => {
                    player.screenshot();
                    osd = Some("SCREENSHOT  → DESKTOP".into());
                }
                _ => {}
            }
        }

        // Over the sidebar the wheel scrolls the list instead of changing volume.
        let over_side = self.side.open
            && ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| self.side.rect.contains(p));
        // With the quick settings or the speed menu open, the wheel belongs to
        // them (their lists scroll), never to the volume.
        let menu_open = self.quick.open || self.speed_menu;
        if over_side {
            self.side.scroll -= scroll;
        } else if menu_open {
        } else if scroll != 0.0 && !s.idle && self.vr.format.is_some() {
            want_zoom = Some(scroll.signum() as f64 * vr::WHEEL_STEP);
        } else if scroll != 0.0 && !s.idle && cmd {
            want_zoom = Some(scroll.signum() as f64 * ZOOM_STEP);
        } else if scroll != 0.0 && !s.idle {
            let v = s.volume + scroll.signum() as f64 * 5.0;
            player.set_volume(v);
            osd = Some(format!("VOLUME  {}%", v.clamp(0.0, 150.0).round()));
        }

        if let Some(t) = osd {
            self.show_osd(ctx, t);
        }
        if open_dialog {
            self.open_dialog();
        }
        if want_next {
            self.play_next(ctx);
        }
        if want_prev {
            self.play_prev(ctx);
        }
        if want_side {
            self.show_side(ctx, false);
        }
        if want_marks {
            self.show_side(ctx, true);
        }
        if let Some(forward) = want_chapter {
            self.jump_chapter(ctx, forward);
        }
        if want_bookmark {
            self.add_bookmark(ctx);
        }
        if want_fav {
            self.toggle_favorite(ctx);
        }
        if want_reveal {
            self.show_osd(ctx, crate::library_ui::reveal_playing(&s.path));
        }
        if want_ab {
            self.press_ab(ctx);
        }
        if let Some(on) = want_frameless {
            self.set_frameless(ctx, on);
        }
        if let Some(d) = want_zoom {
            self.zoom_view(ctx, d, true);
        }
        if want_view_reset {
            self.reset_view(ctx, true);
        }
        if want_vr {
            self.toggle_vr(ctx);
        }
        if want_on_top {
            self.toggle_on_top(ctx);
        }
        if want_pip {
            self.toggle_pip(ctx);
        }
    }

    /// A click on the picture plays or pauses, once it's clear that it isn't
    /// the start of a double-click.
    pub(super) fn handle_video_click(&mut self, ctx: &egui::Context, surface: &egui::Response, stage: Rect, idle: bool) {
        let now = ctx.input(|i| i.time);
        if surface.double_clicked() || idle {
            self.pending_click = None;
        } else if surface.clicked() {
            let pos = ctx.input(|i| i.pointer.interact_pos());
            // These all have their own use for a click: the bars' empty parts,
            // the sidebar, and a click that just closes an open menu or panel.
            let on_bar = pos.is_some_and(|p| p.y > stage.bottom() - BAR_H - 8.0 && p.x < stage.right());
            let on_side = pos.is_some_and(|p| self.side.rect.contains(p));
            let menu_open = self.speed_menu || self.quick.open;
            if !self.pip.on && !on_bar && !on_side && !menu_open {
                self.pending_click = Some(now);
            }
        }
        let Some(at) = self.pending_click else { return };
        let left = CLICK_DELAY_SECS - (now - at);
        if left > 0.0 {
            ctx.request_repaint_after_secs(left as f32);
            return;
        }
        self.pending_click = None;
        if let Some(player) = &self.player {
            let resuming = player.state.paused || player.state.eof;
            player.toggle_pause();
            self.show_osd(ctx, if resuming { "PLAY" } else { "PAUSE" });
        }
    }

    pub(super) fn handle_media_key(&mut self, ctx: &egui::Context, cmd: MediaCmd) {
        match cmd {
            MediaCmd::Next => self.play_next(ctx),
            MediaCmd::Prev => self.play_prev(ctx),
            MediaCmd::Toggle | MediaCmd::Play | MediaCmd::Pause | MediaCmd::Stop => {
                let Some(player) = &self.player else { return };
                match cmd {
                    MediaCmd::Toggle => player.toggle_pause(),
                    MediaCmd::Play => player.mpv.set_flag("pause", false),
                    MediaCmd::Pause => player.mpv.set_flag("pause", true),
                    _ => player.stop(),
                }
            }
        }
    }
}
