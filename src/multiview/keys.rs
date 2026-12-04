//! Keyboard shortcuts while in multi-view.

use super::*;

impl MultiView {
    /// Keys for the focused slot. Returns an OSD message and whether to restore the window frame.
    pub fn handle_key(&mut self, ctx: &egui::Context, key: Key, modifiers: egui::Modifiers, main: &Player, frameless: bool) -> (Option<String>, bool) {
        let mut osd = None;
        let mut exit_frameless = false;
        let focus = self.focus;
        match key {
            // The focused video fills its slot, or goes back.
            Key::F | Key::Enter => {
                self.toggle_fill(focus, main);
                return (osd, exit_frameless);
            }
            // Toggle single-screen full-player view for the focused slot.
            Key::Z => {
                if !self.is_empty(focus, main) {
                    self.toggle_max(focus, main);
                    osd = Some(if self.maximized.is_some() {
                        tr("Enlarge in the window").into()
                    } else {
                        tr("Back to multi-view").into()
                    });
                }
                return (osd, exit_frameless);
            }
            Key::Escape => {
                if self.menu.take().is_some() {
                    return (osd, exit_frameless);
                }
                if self.is_filled(focus) {
                    self.toggle_fill(focus, main);
                } else if !self.exit_max(main) {
                    if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                    } else {
                        exit_frameless = frameless;
                    }
                }
                return (osd, exit_frameless);
            }
            Key::Tab => {
                // Move focus to the next slot with a video (even if current focus is empty).
                let shown: Vec<Content> = self.layout.contents().into_iter().filter(|c| !self.is_empty(*c, main)).collect();
                if !shown.is_empty() {
                    let next = shown.iter().position(|c| *c == focus).map_or(0, |i| (i + 1) % shown.len());
                    self.focus = shown[next];
                }
                return (osd, exit_frameless);
            }
            _ => {}
        }
        let Some(p) = self.player(focus, main) else { return (osd, exit_frameless) };
        match key {
            Key::Space | Key::K => {
                self.toggle_pause(focus, main);
                osd = Some(if p.state.paused || p.state.eof { "PLAY".into() } else { "PAUSE".into() });
            }
            Key::ArrowLeft | Key::ArrowRight => {
                let d = if key == Key::ArrowLeft { -5.0 } else { 5.0 };
                self.seek_by(focus, main, d);
                osd = Some(format!("{} 5s", if d < 0.0 { "<<" } else { ">>" }));
            }
            Key::ArrowUp | Key::ArrowDown => {
                let v = (p.state.volume + if key == Key::ArrowUp { 5.0 } else { -5.0 }).clamp(0.0, 150.0);
                p.set_volume(v);
                osd = Some(format!("VOLUME  {}%", v.round()));
            }
            Key::M => {
                p.toggle_mute();
                osd = Some(if p.state.muted { "UNMUTE".into() } else { "MUTE".into() });
            }
            Key::E if modifiers.command => {
                osd = Some(crate::library_ui::reveal_playing(&p.state.path).into());
            }
            // One frame at a time, in the focused video only (even when linked).
            Key::Comma | Key::Period if !modifiers.command => {
                let forward = key == Key::Period;
                p.frame_step(forward);
                osd = Some(if forward { tr("Next frame").into() } else { tr("Previous frame").into() });
            }
            _ => {}
        }
        (osd, exit_frameless)
    }
}
