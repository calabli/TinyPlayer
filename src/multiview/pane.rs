//! One extra player in a slot, with its own video target.

use super::*;

/// An extra player with its own render target.
pub(super) struct Pane {
    // Field order matters: the render context must drop before the player.
    pub(super) render: Option<RenderContext>,
    pub(super) video: Option<VideoTarget>,
    pub(super) player: Player,
    pub(super) tracker: Tracker,
    pub(super) error: Option<String>,
    /// Opened once the render context exists: mpv's embedded video output
    /// gives up on a file that starts before it has somewhere to draw.
    pub(super) pending: Option<String>,
    /// The file last asked for.
    pub(super) path: String,
}

impl Pane {
    pub(super) fn new(ctx: &egui::Context, settings: &Settings, incognito: bool, path: &str) -> Result<Self, String> {
        let player = Player::new()?;
        let wake = ctx.clone();
        player.mpv.set_wakeup(Box::new(move || wake.request_repaint()));
        player.apply_settings(settings);
        player.set_volume(PANE_VOLUME);
        Ok(Self {
            render: None,
            video: None,
            player,
            tracker: Tracker::for_pane(settings.clone(), incognito),
            error: None,
            pending: Some(path.to_string()),
            path: path.to_string(),
        })
    }

    /// GL objects are made on the UI thread, where the context is current.
    pub(super) fn ensure_gl(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame, gpa: &ProcAddr, spare: &mut Vec<VideoTarget>) {
        if self.render.is_some() || self.error.is_some() {
            return;
        }
        let Some(gl) = frame.gl().cloned() else { return };
        let repaint = ctx.clone();
        match RenderContext::new(&self.player.mpv, gpa.clone(), Box::new(move || repaint.request_repaint())) {
            Ok(r) => self.render = Some(r),
            Err(e) => {
                self.error = Some(e);
                return;
            }
        }
        match spare.pop().map_or_else(|| VideoTarget::new(&gl, frame), Ok) {
            Ok(v) => self.video = Some(v),
            Err(e) => self.error = Some(e),
        }
        if let Some(path) = self.pending.take() {
            self.player.open(&path);
        }
    }

    /// Opens a file now if the pane can draw, else as soon as it can.
    pub(super) fn open(&mut self, path: &str) {
        self.path = path.to_string();
        if self.render.is_some() {
            self.player.open(path);
        } else {
            self.pending = Some(path.to_string());
        }
    }

    /// Stops the pane and hands back its video target for the next pane.
    pub(super) fn destroy(mut self, gl: Option<&glow::Context>) -> Option<VideoTarget> {
        self.tracker.finish_now();
        self.player.stop();
        self.render = None;
        let mut video = self.video.take()?;
        video.release(gl?);
        Some(video)
    }
}
