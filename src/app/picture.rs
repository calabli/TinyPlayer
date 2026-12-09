//! How the picture is shown: zoom and pan, panoramas, and black-bar cropping.

use super::*;

/// Panorama (VR) state for the playing file.
#[derive(Default)]
pub(super) struct Panoramic {
    /// The playing file's panoramic format; None for an ordinary video.
    pub(super) format: Option<vr::Format>,
    pub(super) look: vr::Look,
    /// A new file's format is decided once its frame size is known.
    pub(super) pending: bool,
    /// The panorama pass failed; turned off before the next frame.
    pub(super) error: Option<String>,
}

impl App {
    pub(super) fn apply_view(&mut self, ctx: &egui::Context, osd: bool) {
        if let Some(p) = &self.player {
            p.set_view(self.now.view);
        }
        if osd {
            self.show_osd(ctx, tf("Zoom  {}%", &[&self.now.view.percent()]));
        }
    }

    /// `delta` is in log2 steps. A panorama changes its field of view instead.
    pub(super) fn zoom_view(&mut self, ctx: &egui::Context, delta: f64, osd: bool) {
        if self.vr.format.is_some() {
            self.vr.look.zoom_by(delta);
            if osd {
                self.show_osd(ctx, tf("Field of view  {}°", &[&self.vr.look.fov_degrees()]));
            }
        } else {
            self.now.view.zoom_by(delta);
            self.apply_view(ctx, osd);
        }
    }

    pub(super) fn reset_view(&mut self, ctx: &egui::Context, osd: bool) {
        if self.vr.format.is_some() {
            self.vr.look = vr::Look::default();
            if osd {
                self.show_osd(ctx, tf("Field of view  {}°", &[&self.vr.look.fov_degrees()]));
            }
        } else {
            self.now.view = View::default();
            self.apply_view(ctx, osd);
        }
    }

    /// `remember` keeps the choice for this file. Zoom and crop don't apply
    /// to a panorama, so they're dropped.
    pub(super) fn set_vr(&mut self, ctx: &egui::Context, format: Option<vr::Format>, remember: bool) {
        if self.vr.format.is_none() {
            self.vr.look = vr::Look::default();
        }
        self.vr.format = format;
        self.now.view = View::default();
        self.quick.crop = Crop::Off;
        let Some(p) = &self.player else { return };
        p.set_view(self.now.view);
        p.set_crop(None);
        p.set_panorama(format.is_some(), &self.tracker.settings);
        if remember && !self.tracker.incognito
            && let (Some(store), Some(key)) = (&self.tracker.store, crate::history::file_key(&p.state.path)) {
                store.set_value(&format!("vr:{key}"), vr::Format::stored(format));
            }
        let text = format.map_or_else(|| tr("VR panorama off").to_string(), |f| format!("VR  {}", f.label()));
        self.show_osd(ctx, text);
    }

    pub(super) fn toggle_vr(&mut self, ctx: &egui::Context) {
        let Some(p) = &self.player else { return };
        let (w, h) = (p.state.width, p.state.height);
        let format = match self.vr.format {
            Some(_) => None,
            None => Some(vr::from_name(&p.state.path, w, h).unwrap_or_else(|| vr::guess(w, h))),
        };
        self.set_vr(ctx, format, true);
    }

    /// The choice saved for a file wins over what its name suggests.
    pub(super) fn sync_vr(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.vr.error.take() {
            eprintln!("VR: {e}");
            self.set_vr(ctx, None, false);
            self.show_osd(ctx, tr("This computer's graphics can't show VR panoramas"));
        }
        if !self.vr.pending || self.now.opening_at_frame.is_some() {
            return;
        }
        let Some(p) = &self.player else { return };
        let size = |name| p.mpv.get_string(name).and_then(|v| v.parse::<i64>().ok());
        let (Some(w), Some(h)) = (size("video-params/w"), size("video-params/h")) else { return };
        self.vr.pending = false;
        let saved = match (&self.tracker.store, crate::history::file_key(&p.state.path)) {
            (Some(store), Some(key)) => store.get_value(&format!("vr:{key}")),
            _ => None,
        };
        let format = match saved {
            Some(text) => vr::Format::from_stored(&text),
            None => vr::from_name(&p.state.path, w, h),
        };
        if format.is_some() {
            self.set_vr(ctx, format, false);
        }
    }

    pub(super) fn apply_crop(&mut self, ctx: &egui::Context) {
        let Some(p) = &self.player else { return };
        match self.quick.crop {
            Crop::Off => p.set_crop(None),
            Crop::Ratio(r) => {
                let area = view::crop_to_ratio(p.state.width, p.state.height, r);
                p.set_crop(area.as_deref());
                if area.is_none() {
                    self.show_osd(ctx, tr("Already this shape"));
                }
            }
            Crop::Auto if p.state.path.contains("://") => self.show_osd(ctx, tr("Local files only")),
            Crop::Auto => {
                self.crop_detect.start(ctx, p.state.path.clone());
                self.show_osd(ctx, tr("Detecting black bars…"));
            }
        }
    }

    pub(super) fn on_crop_detected(&mut self, ctx: &egui::Context, path: &str, area: Option<crate::crop_detect::Area>) {
        let Some(p) = &self.player else { return };
        // The viewer may have moved on while the detector ran.
        if path != p.state.path || self.quick.crop != Crop::Auto {
            return;
        }
        let frame = (p.state.width, p.state.height);
        match area.and_then(|a| view::crop_from_detected(frame, a)) {
            Some(crop) => {
                p.set_crop(Some(&crop));
                self.show_osd(ctx, tr("Black bars removed"));
            }
            None => {
                self.quick.crop = Crop::Off;
                self.show_osd(ctx, tr("No black bars found"));
            }
        }
    }

    /// The video surface. Without a title bar it drags the window; a zoomed
    /// picture is dragged around instead, and a panorama turned.
    pub(super) fn video_surface(&mut self, ui: &mut egui::Ui, s: &crate::player::State, full: Rect) -> egui::Response {
        let ctx = ui.ctx().clone();
        let zoomed = self.now.view.zoomed() && !self.window.pip.on;
        let panorama = self.vr.format.filter(|_| !self.window.pip.on);
        let draggable = self.window.frameless || zoomed || panorama.is_some();
        let sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
        let surface = ui.interact(full, ui.scope_id().with("surface"), sense);
        if let Some(format) = panorama {
            if surface.dragged() {
                let d = surface.drag_delta();
                self.vr.look.drag(d.x as f64, d.y as f64, full.height() as f64, format.span);
            }
            if surface.hovered() {
                ctx.set_cursor_icon(if surface.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            }
        } else if self.window.frameless && !zoomed && surface.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        } else if zoomed {
            if surface.dragged() {
                let fit = view::fit_size((s.width as f64, s.height as f64), (full.width() as f64, full.height() as f64));
                let d = surface.drag_delta();
                let scale = self.now.view.scale();
                self.now.view.pan_by(d.x as f64 / (fit.0 * scale), d.y as f64 / (fit.1 * scale));
                self.apply_view(&ctx, false);
            }
            if surface.hovered() {
                ctx.set_cursor_icon(if surface.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            }
        }
        surface
    }

    /// Draws the main video, full window; in multi-view it returns the texture
    /// for its slot instead.
    pub(super) fn paint_video(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        painter: &egui::Painter,
        full: Rect,
        video_rect: Rect,
        s: &crate::player::State,
    ) -> Option<egui::TextureId> {
        let multi = self.multi.on;
        let mut main_texture = None;
        if !s.idle && video_rect.width() >= 1.0 && video_rect.height() >= 1.0
            && let (Some(video), Some(render), Some(gl)) = (&mut self.video, &self.render, frame.gl().cloned()) {
                let ppp = ctx.pixels_per_point();
                let px = [(video_rect.width() * ppp).round() as i32, (video_rect.height() * ppp).round() as i32];
                let aspect = px[0].max(1) as f64 / px[1].max(1) as f64;
                let pano = self.vr.format.filter(|_| !multi).map(|f| Panorama {
                    view: self.vr.look.projection(f, aspect),
                    size: self.vr.look.render_size(f, [s.width as i32, s.height as i32], px[1]),
                });
                match video.update(&gl, frame, render, px, pano) {
                    Ok(texture) if multi => main_texture = Some(texture),
                    Ok(texture) => {
                        painter.image(
                            texture,
                            full,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    Err(e) => self.vr.error = Some(e),
                }
            }
        main_texture
    }
}
