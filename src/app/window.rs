//! The window itself: title bar, always on top, and picture-in-picture.

use super::*;

/// Picture-in-picture: the small floating window.
pub(super) struct Pip {
    pub(super) on: bool,
    /// Where the window goes back to when leaving picture-in-picture.
    pub(super) restore: Option<crate::WindowPlace>,
    /// Longest side of the floating window, kept when it's reopened.
    pub(super) side: f32,
    pub(super) resize: Option<float_window::Resize>,
}

/// State owned by the native window, independent of the loaded media.
pub(super) struct NativeWindow {
    pub(super) pip: Pip,
    pub(super) place: Option<crate::WindowPlace>,
    pub(super) frameless: bool,
    pub(super) always_on_top: bool,
    title: String,
    /// The place it opened at has been checked.
    placed: bool,
}

impl Default for NativeWindow {
    fn default() -> Self {
        Self {
            pip: Pip { on: false, restore: None, side: PIP_MAX_SIDE, resize: None },
            place: None,
            frameless: false,
            always_on_top: false,
            title: "TinyPlayer".into(),
            placed: false,
        }
    }
}

/// Picture-in-picture window size: fits the video, longest side `side`.
pub(super) fn pip_size(width: i64, height: i64, side: f32) -> egui::Vec2 {
    let aspect = if width > 0 && height > 0 { width as f32 / height as f32 } else { 16.0 / 9.0 };
    let size = if aspect >= 1.0 {
        vec2(side, side / aspect)
    } else {
        vec2(side * aspect, side)
    };
    size.max(PIP_MIN_SIZE.into()).round()
}

/// Shrinks `size` to leave `PIP_MARGIN` around it on the screen.
pub(super) fn pip_fit(size: egui::Vec2, monitor: egui::Vec2) -> egui::Vec2 {
    let room = monitor - vec2(PIP_MARGIN, PIP_MARGIN) * 2.0;
    (size * (room.x / size.x).min(room.y / size.y).min(1.0)).round()
}

impl App {
    /// Once, at the start: a window that opened on a screen that isn't there
    /// any more comes to one that is.
    pub(super) fn bring_on_screen(&mut self, ctx: &egui::Context) {
        if self.window.placed {
            return;
        }
        let (outer, inner, special) = ctx.input(|i| {
            let vp = i.viewport();
            (vp.outer_rect, vp.inner_rect, [vp.maximized, vp.fullscreen, vp.minimized].contains(&Some(true)))
        });
        let (Some(outer), Some(inner)) = (outer, inner) else { return };
        self.window.placed = true;
        if special {
            return;
        }
        if let Some(to) = screens::brought_back(outer, &screens::list(ctx.pixels_per_point())) {
            let frame = outer.size() - inner.size();
            ctx.send_viewport_cmd(ViewportCommand::InnerSize((to.size() - frame).max(NORMAL_MIN_SIZE.into())));
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(to.min));
        }
    }

    /// The title bar goes away in picture-in-picture and, when that's on,
    /// during playback. It comes back for the library, which needs it, and
    /// for full screen, which manages the window by itself.
    pub(super) fn sync_window_frame(&mut self, ctx: &egui::Context) {
        let playing = self.player.as_ref().is_some_and(|p| {
            !p.state.idle || (self.multi.on && self.multi.video_count(p) > 0)
        });
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let wanted = self.window.pip.on || (self.tracker.settings.frameless && playing && !fullscreen);
        if wanted != self.window.frameless {
            self.window.frameless = wanted;
            ctx.send_viewport_cmd(ViewportCommand::Decorations(!wanted));
        }
    }

    pub(super) fn set_frameless(&mut self, ctx: &egui::Context, on: bool) {
        self.tracker.settings.frameless = on;
        self.tracker.save_settings();
        self.show_osd(ctx, if on { tr("Frameless: on") } else { tr("Frameless: off") });
    }

    pub(super) fn apply_window_level(&self, ctx: &egui::Context) {
        let on_top = self.window.always_on_top || self.window.pip.on;
        let level = if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
    }

    pub(super) fn toggle_on_top(&mut self, ctx: &egui::Context) {
        self.window.always_on_top = !self.window.always_on_top;
        self.apply_window_level(ctx);
        self.show_osd(ctx, if self.window.always_on_top { tr("Always on top: on") } else { tr("Always on top: off") });
    }

    /// Shrinks the window to a borderless, always-on-top video in the corner
    /// of the screen it's on, or puts it back where it was.
    pub(super) fn toggle_pip(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            self.show_osd(ctx, tr("Exit full screen first"));
            return;
        }
        self.window.pip.on = !self.window.pip.on;
        self.window.pip.resize = None;
        self.apply_window_level(ctx);
        float_window::follow_spaces(self.window.pip.on);
        if self.window.pip.on {
            self.window.pip.restore = self.window.place;
            self.side.open = false;
            self.side.rect = Rect::NOTHING;
            self.speed_menu = false;
            self.quick.close();
            let (w, h) = self.player.as_ref().map_or((0, 0), |p| (p.state.width, p.state.height));
            let (outer, monitor) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().monitor_size));
            let room = outer
                .and_then(|window| screens::of(window, &screens::list(ctx.pixels_per_point())))
                .map(|screen| screen.work)
                .or(monitor.map(|size| Rect::from_min_size(egui::Pos2::ZERO, size)));
            let size = pip_size(w, h, self.window.pip.side);
            let size = room.map_or(size, |room| pip_fit(size, room.size()));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(PIP_MIN_SIZE.into()));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            if let Some(room) = room {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(screens::corner(room, size, PIP_MARGIN)));
            }
        } else {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(NORMAL_MIN_SIZE.into()));
            if let Some(p) = self.window.pip.restore.take() {
                self.window.place = Some(p);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(p.w, p.h)));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(p.x, p.y)));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(p.maximized));
            }
        }
    }

    /// Edge and corner grips of the floating window. Called after the video
    /// surface so they take the press, and before the buttons so those win.
    pub(super) fn pip_resize_grips(&mut self, ui: &mut egui::Ui, full: Rect, aspect: f32) {
        let ctx = ui.ctx().clone();
        let window = ctx.input(|i| i.viewport().inner_rect);
        for grip in float_window::Grip::ALL {
            let rect = grip.rect(full, PIP_GRIP_EDGE, PIP_GRIP_CORNER);
            let id = ui.scope_id().with(("pip_grip", grip.x, grip.y));
            let resp = ui.interact(rect, id, Sense::drag());
            if resp.hovered() {
                ctx.set_cursor_icon(grip.cursor());
            }
            if resp.drag_started() {
                self.window.pip.resize = window.and_then(|w| float_window::Resize::begin(grip, w));
            }
        }

        let Some(resize) = self.window.pip.resize else { return };
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.window.pip.resize = None;
            return;
        }
        ctx.set_cursor_icon(resize.grip().cursor());
        ctx.request_repaint();
        let screen = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(f32::MAX, f32::MAX));
        let target = resize.target(ctx.pixels_per_point(), aspect, PIP_MIN_SIZE.into(), screen);
        if let (Some(target), Some(window)) = (target, window)
            && target != window {
                self.window.pip.side = target.width().max(target.height());
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(target.size()));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(target.min));
            }
    }

    /// Picture-in-picture only has room for play/pause and the way back.
    pub(super) fn draw_pip_controls(&mut self, ui: &mut egui::Ui, full: Rect, alpha: f32) {
        let Some(player) = &self.player else { return };
        let painter = ui.painter().clone();
        painter.rect_filled(full, 0.0, theme::scrim((90.0 * alpha) as u8));
        let color = Color32::WHITE.gamma_multiply(alpha);

        let play = Rect::from_center_size(full.center(), vec2(48.0, 48.0));
        let resp = ui.interact(play, ui.scope_id().with("pip_play"), Sense::click());
        let paused = player.state.paused || player.state.eof;
        icons::draw(&painter, if paused { Icon::Play } else { Icon::Pause }, play.center(), 30.0, color);
        if resp.clicked() {
            player.toggle_pause();
        }

        let back = Rect::from_center_size(pos2(full.right() - 22.0, full.top() + 22.0), vec2(32.0, 32.0));
        let resp = ui.interact(back, ui.scope_id().with("pip_back"), Sense::click());
        icons::draw(&painter, Icon::PictureInPicture, back.center(), 18.0, color);
        if resp.clicked() {
            self.toggle_pip(ui.ctx());
        }
    }

    /// Remembers where the window is, skipping fullscreen and minimized states,
    /// and the frame picture-in-picture exits while the viewport still reports
    /// the small rect.
    pub(super) fn remember_window_place(&mut self, ctx: &egui::Context, was_pip: bool) {
        ctx.input(|i| {
            let vp = i.viewport();
            if !self.window.pip.on && !was_pip && vp.fullscreen != Some(true) && vp.minimized != Some(true)
                && let (Some(outer), Some(inner)) = (vp.outer_rect, vp.inner_rect) {
                    let maximized = vp.maximized == Some(true);
                    let prev = self.window.place;
                    self.window.place = Some(if maximized {
                        // Keep the restored size from before maximizing.
                        crate::WindowPlace { maximized: true, ..prev.unwrap_or(crate::WindowPlace::from_rects(outer, inner, true)) }
                    } else {
                        crate::WindowPlace::from_rects(outer, inner, false)
                    });
                }
        });
    }

    /// The window title shows what's playing, except in private mode, where the
    /// OS (Dock, taskbar, window switchers) only sees "TinyPlayer".
    pub(super) fn sync_window_title(&mut self, ctx: &egui::Context, s: &crate::player::State) {
        let media = if s.idle { String::new() } else { s.title.clone() };
        if media != self.shown_title {
            // New media: show the controls briefly so the user sees what loaded.
            self.last_activity = ctx.input(|i| i.time);
            self.shown_title = media;
        }
        let win_title = if self.shown_title.is_empty() || self.tracker.incognito { "TinyPlayer" } else { self.shown_title.as_str() };
        if win_title != self.window.title {
            self.window.title = win_title.to_string();
            ctx.send_viewport_cmd(ViewportCommand::Title(self.window.title.clone()));
        }
    }
}
