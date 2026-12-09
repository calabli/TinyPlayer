//! Audio output devices: which one is in use, and the volume each keeps.

use eframe::egui;

use crate::audio_output::{DeviceVolumes, OutputDevice, OutputMonitor};

use super::App;

pub(super) struct AudioOutputs {
    pub monitor: OutputMonitor,
    /// The device in use, once the monitor has reported it.
    pub device: Option<OutputDevice>,
    pub volumes: DeviceVolumes,
}

impl AudioOutputs {
    pub fn new(ctx: egui::Context, volumes: DeviceVolumes) -> Self {
        Self { monitor: OutputMonitor::start(ctx), device: None, volumes }
    }
}

impl App {
    /// Writes any device volume that's due. `force` skips the wait.
    pub(super) fn save_device_volume(&mut self, now: f64, force: bool) {
        if let (Some((id, device)), Some(store)) = (self.audio.volumes.take_unsaved(now, force), &self.tracker.store) {
            store.set_device_volume(&id, &device);
        }
    }

    /// Switches to the volume of the output device in use, and keeps that
    /// device's volume up to date.
    pub(super) fn sync_device_volume(&mut self, ctx: &egui::Context) {
        let Some(volume) = self.player.as_ref().map(|p| p.state.volume) else { return };
        let now = ctx.input(|i| i.time);
        if let Some(device) = self.audio.monitor.take_change() {
            self.audio.device = Some(device);
        }
        let wanted = self.audio.device.clone().filter(|_| self.tracker.settings.device_volume);
        let mut osd = None;
        if self.audio.volumes.current() != wanted.as_ref().map(|d| d.id.as_str()) {
            self.save_device_volume(now, true);
            let first = self.audio.volumes.current().is_none();
            match &wanted {
                Some(device) => {
                    let target = self.audio.volumes.switch_to(device, volume, now);
                    if let (Some(v), Some(player)) = (target, &self.player) {
                        player.restore_volume(v);
                    }
                    if !first {
                        osd = Some(format!("{}  VOLUME  {}%", device.name, target.unwrap_or(volume).round()));
                    }
                }
                None => self.audio.volumes.leave(),
            }
        }
        self.audio.volumes.observe(volume, now);
        self.save_device_volume(now, false);
        if self.audio.volumes.pending() {
            ctx.request_repaint_after_secs(0.5);
        }
        if let Some(text) = osd {
            self.show_osd(ctx, text);
        }
    }

    /// A volume changed on the settings page.
    pub(super) fn set_device_volume(&mut self, ctx: &egui::Context, id: &str, volume: f64) {
        let now = ctx.input(|i| i.time);
        let Some((device, current)) = self.audio.volumes.set(id, volume, now) else { return };
        if let Some(store) = &self.tracker.store {
            store.set_device_volume(id, &device);
        }
        if let (true, Some(player)) = (current, &self.player) {
            player.set_volume(device.volume);
        }
    }

}
