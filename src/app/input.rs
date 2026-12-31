//! Keyboard, mouse wheel, clicks on the video, and media keys.

use super::*;

/// What one frame's input holds.
pub(super) struct InputFrame {
    dropped: Vec<String>,
    keys: Vec<(Key, egui::Modifiers)>,
    wheels: Vec<(f32, egui::Modifiers)>,
    moved: bool,
}

fn read_input(ctx: &egui::Context) -> InputFrame {
    ctx.input(|i| {
        let dropped: Vec<String> = i
            .raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_string_lossy().into_owned())
            .filter(|p| !p.is_empty())
            .collect();
        let mut keys = Vec::new();
        let mut wheels = Vec::new();
        for e in &i.events {
            match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => keys.push((*key, *modifiers)),
                egui::Event::MouseWheel { delta, modifiers, .. } if delta.y != 0.0 => {
                    // Combine adjacent events with the same mode to keep a
                    // single scroll gesture from stepping the volume twice.
                    if let Some((sum, previous)) = wheels.last_mut()
                        && previous == modifiers {
                        *sum += delta.y;
                    } else {
                        wheels.push((delta.y, *modifiers));
                    }
                }
                _ => {}
            }
        }
        InputFrame {
            dropped,
            keys,
            wheels,
            moved: i.pointer.delta() != egui::Vec2::ZERO,
        }
    })
}

/// How far to scroll what's in `rect`, in points; None if the pointer is
/// elsewhere. Raw wheel events count a mouse's notches in lines and a
/// trackpad's in points; egui's delta has both in points, and spreads a notch
/// over a few frames.
fn scroll_over(ctx: &egui::Context, rect: Rect) -> Option<f32> {
    ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| rect.contains(p)).then(|| i.smooth_scroll_delta().y))
}

impl App {
    pub(super) fn handle_input(&mut self, ctx: &egui::Context) {
        if self.player.is_none() {
            return;
        }
        let InputFrame { dropped, keys, wheels, moved } = read_input(ctx);

        let now = ctx.input(|i| i.time);
        if moved || !keys.is_empty() || !wheels.is_empty() {
            self.last_activity = now;
        }
        if !dropped.is_empty() {
            self.on_drop(ctx, dropped);
        }
        if ctx.egui_wants_keyboard_input() || self.update_dialog_visible() || self.lock.dialog.is_some() {
            return;
        }
        for (key, modifiers) in keys {
            if self.handle_global_key(ctx, key, modifiers) {
                continue;
            }
            let Some(player) = &self.player else { return };
            if self.multi.on {
                let (message, exit_frameless) = self.multi.handle_key(ctx, key, modifiers, player, self.window.frameless);
                if let Some(text) = message {
                    self.show_osd(ctx, text);
                }
                if exit_frameless {
                    self.set_frameless(ctx, false);
                } else if key == Key::H && !modifiers.command
                    && self.player.as_ref().is_some_and(|p| self.multi.video_count(p) > 0) {
                    self.set_frameless(ctx, !self.tracker.settings.frameless);
                }
            } else {
                let state = player.state.clone();
                self.player_key(ctx, key, modifiers, &state);
            }
        }
        if self.settings_overlay.open || self.multi.on {
            return;
        }
        // Over the sidebar the wheel scrolls the list instead of changing volume.
        if self.side.open && let Some(delta) = scroll_over(ctx, self.side.rect) {
            self.side.scroll -= delta;
        } else if !wheels.is_empty()
            && let Some(player) = &self.player {
                let state = player.state.clone();
                for (scroll, modifiers) in wheels {
                    self.wheel(ctx, scroll, modifiers.command, &state);
                }
            }
    }

    fn handle_global_key(&mut self, ctx: &egui::Context, key: Key, modifiers: egui::Modifiers) -> bool {
        if key == Key::N && modifiers.command {
            if self.reload_multi_window() {
                crate::single_instance::open_new_window(&[]);
            } else {
                self.show_osd(ctx, tr("Several windows are off. Turn them on at the top of the player or in Settings → Interface"));
            }
            return true;
        }
        if key == Key::Comma && modifiers.command {
            self.settings_overlay.open = !self.settings_overlay.open;
            return true;
        }
        if self.settings_overlay.open {
            if key == Key::Escape && !self.settings_overlay.panel.cancel_dialog() {
                self.settings_overlay.open = false;
            }
            return true;
        }
        if key == Key::P && modifiers.command && modifiers.shift {
            let incognito = !self.tracker.incognito;
            self.set_incognito(incognito);
            self.show_osd(ctx, if incognito { tr("Private mode on") } else { tr("Private mode off") });
            return true;
        }
        false
    }

    fn handle_resume_key(&mut self, ctx: &egui::Context, key: Key) -> bool {
        let Some((pos, _)) = self.now.resume_prompt else { return false };
        match key {
            Key::Enter => {
                if let Some(player) = &self.player {
                    player.seek_to(pos, true);
                }
                self.now.resume_prompt = None;
                self.show_osd(ctx, format!("RESUME  {}", fmt_time(pos)));
                true
            }
            Key::Escape => {
                self.now.resume_prompt = None;
                true
            }
            _ => false,
        }
    }

    /// Player shortcuts, one key at a time.
    fn player_key(&mut self, ctx: &egui::Context, key: Key, modifiers: egui::Modifiers, s: &crate::player::State) {
        if self.handle_resume_key(ctx, key) {
            return;
        }
        let Some(player) = &self.player else { return };
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let (cmd, shift) = (modifiers.command, modifiers.shift);
        match key {
            Key::O if cmd => self.open_dialog(),
            Key::D if cmd && !s.idle => self.toggle_favorite(ctx),
            Key::E if cmd && !s.idle => self.show_osd(ctx, crate::library_ui::reveal_playing(&s.path)),
            // Into the recycle bin; ⌘⌫ as in Finder.
            Key::Delete if !cmd && !s.idle => self.bin_playing(ctx),
            Key::Backspace if cmd && !s.idle => self.bin_playing(ctx),
            Key::Home if !s.idle => {
                player.seek_to(0.0, true);
                self.now.resume_prompt = None;
                self.show_osd(ctx, "SEEK  00:00");
            }
            Key::Space | Key::K if !cmd && !s.idle => {
                player.toggle_pause();
                self.show_osd(ctx, if s.paused || s.eof { "PLAY" } else { "PAUSE" });
            }
            Key::ArrowLeft | Key::ArrowRight if shift && !s.idle => self.jump_chapter(ctx, key == Key::ArrowRight),
            Key::ArrowLeft | Key::ArrowRight if !s.idle => {
                let step = if cmd { 60.0 } else { 5.0 };
                let d = if key == Key::ArrowLeft { -step } else { step };
                player.seek_by(d);
                let target = (s.position + d).clamp(0.0, s.duration.max(0.0));
                self.show_osd(ctx, format!(
                    "{} {}s   {}",
                    if d < 0.0 { "<<" } else { ">>" },
                    step as i32,
                    fmt_time(target)
                ));
            }
            Key::ArrowUp | Key::ArrowDown if !cmd && !s.idle => {
                let v = s.volume + if key == Key::ArrowUp { 5.0 } else { -5.0 };
                player.set_volume(v);
                self.show_osd(ctx, format!("VOLUME  {}%", v.clamp(0.0, 150.0).round()));
            }
            Key::M if !cmd && !s.idle => {
                player.toggle_mute();
                self.show_osd(ctx, if s.muted { "UNMUTE" } else { "MUTE" });
            }
            Key::F | Key::Enter if !cmd && !self.window.pip.on && !s.idle => {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
            }
            Key::Escape if fullscreen && !self.quick.open => {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
            Key::Escape if self.window.pip.on => self.toggle_pip(ctx),
            Key::Escape if self.window.frameless && !self.quick.open => self.set_frameless(ctx, false),
            Key::OpenBracket | Key::CloseBracket | Key::OpenCurlyBracket | Key::CloseCurlyBracket if !cmd && !s.idle => {
                let dir = if matches!(key, Key::OpenBracket | Key::OpenCurlyBracket) { -1 } else { 1 };
                let sp = if shift { player.nudge_speed(dir) } else { player.step_speed(dir) };
                self.show_osd(ctx, format!("SPEED  {}", fmt_speed(sp)));
            }
            Key::Comma | Key::Period if !cmd && !s.idle => {
                let forward = key == Key::Period;
                player.frame_step(forward);
                self.show_osd(ctx, if forward { tr("Next frame") } else { tr("Previous frame") });
            }
            Key::Equals | Key::Plus if !cmd && !s.idle => self.zoom_view(ctx, ZOOM_STEP, true),
            Key::Minus if !cmd && !s.idle => self.zoom_view(ctx, -ZOOM_STEP, true),
            Key::Num0 if !cmd && !s.idle => self.reset_view(ctx, true),
            Key::V if !cmd && !s.idle => self.toggle_vr(ctx),
            Key::B if cmd && !s.idle => self.add_bookmark(ctx),
            Key::J if !cmd && !s.idle => self.jump_replayed(ctx, !shift),
            Key::B if !s.idle => self.press_ab(ctx),
            Key::G if !cmd && !s.idle && !self.window.pip.on => self.show_side(ctx, true),
            Key::T if !cmd => self.toggle_on_top(ctx),
            Key::I if !cmd && !s.idle => self.toggle_pip(ctx),
            Key::H if !cmd && !s.idle && !self.window.pip.on => {
                self.set_frameless(ctx, !self.tracker.settings.frameless);
            }
            Key::Backspace if !cmd && !s.idle => {
                player.set_speed(1.0);
                self.show_osd(ctx, "SPEED  1.0×");
            }
            Key::C if !cmd && !s.idle => {
                player.cycle_subtitles();
                self.show_osd(ctx, "SUBTITLE  NEXT");
            }
            Key::PageDown | Key::N if !cmd && !s.idle => self.play_next(ctx),
            Key::PageUp | Key::P if !cmd && !s.idle => self.play_prev(ctx),
            Key::L if !cmd && !self.window.pip.on && !s.idle => self.show_side(ctx, false),
            Key::S if cmd && !s.idle => {
                // Says so once it's saved (see on_signal).
                player.screenshot();
            }
            _ => {}
        }
    }

    /// The wheel over the video: zooms a panorama (or with Ctrl/Cmd), or
    /// changes the volume.
    fn wheel(&mut self, ctx: &egui::Context, scroll: f32, cmd: bool, s: &crate::player::State) {
        let Some(player) = &self.player else { return };
        // With the quick settings or the speed menu open, the wheel belongs to
        // them (their lists scroll), never to the volume.
        let menu_open = self.quick.open || self.speed_menu;
        if menu_open {
        } else if scroll != 0.0 && !s.idle && self.vr.format.is_some() {
            self.zoom_view(ctx, scroll.signum() as f64 * vr::WHEEL_STEP, true);
        } else if scroll != 0.0 && !s.idle && cmd {
            self.zoom_view(ctx, scroll.signum() as f64 * ZOOM_STEP, true);
        } else if scroll != 0.0 && !s.idle {
            let v = s.volume + scroll.signum() as f64 * 5.0;
            player.set_volume(v);
            self.show_osd(ctx, format!("VOLUME  {}%", v.clamp(0.0, 150.0).round()));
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
            if !self.window.pip.on && !on_bar && !on_side && !menu_open {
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
                if self.multi.on {
                    self.multi.media_key(cmd, player);
                    return;
                }
                match cmd {
                    MediaCmd::Toggle => player.toggle_pause(),
                    MediaCmd::Play => player.play(),
                    MediaCmd::Pause => player.mpv.set_flag("pause", true),
                    _ => player.stop(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scrolls one event over a 100-point square and returns how far it went.
    fn scrolled(unit: egui::MouseWheelUnit, delta: f32, pointer: egui::Pos2) -> Option<f32> {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(100.0, 100.0));
        let mut events = vec![
            egui::Event::PointerMoved(pointer),
            egui::Event::MouseWheel {
                unit, delta: vec2(0.0, delta), phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE, source: egui::MouseWheelSource::Unknown,
            },
        ];
        let mut total = None;
        for frame in 0..60 {
            ctx.begin_pass(egui::RawInput {
                time: Some(frame as f64 / 60.0),
                events: std::mem::take(&mut events),
                ..Default::default()
            });
            if let Some(d) = scroll_over(&ctx, rect) {
                *total.get_or_insert(0.0) += d;
            }
            ctx.end_pass().textures_delta.clear();
        }
        total
    }

    #[test]
    fn a_wheel_notch_scrolls_the_list_by_lines_and_a_trackpad_by_points() {
        let inside = pos2(50.0, 50.0);
        let notch = scrolled(egui::MouseWheelUnit::Line, -1.0, inside).unwrap();
        assert!((notch + 40.0).abs() < 0.5, "one notch went {notch} points");
        let swipe = scrolled(egui::MouseWheelUnit::Point, -6.0, inside).unwrap();
        assert!((swipe + 6.0).abs() < 0.01, "a 6-point swipe went {swipe} points");
        assert_eq!(scrolled(egui::MouseWheelUnit::Line, -1.0, pos2(150.0, 50.0)), None);
    }

    #[test]
    fn a_key_keeps_the_modifiers_it_had_when_pressed() {
        let ctx = egui::Context::default();
        let chord = egui::Modifiers { command: true, shift: true, ..Default::default() };
        ctx.begin_pass(egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(chord),
                egui::Event::Key {
                    key: Key::P, physical_key: None, pressed: true, repeat: false, modifiers: chord,
                },
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ],
            ..Default::default()
        });
        assert_eq!(read_input(&ctx).keys, [(Key::P, chord)]);
        assert!(!ctx.input(|i| i.modifiers.command));
        ctx.end_pass().textures_delta.clear();
    }
}
