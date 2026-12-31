//! In-player quick settings, opened from the control bar's gear:
//! Subtitles / Subtitle style / Sound / Equalizer / Picture / Enhance / Color / VR. Anchored above the bar at the bottom-right.
//!
//! Aspect, hardware decoding, enhancement, tone mapping, interpolation,
//! subtitle size/position/style, normalization and the equalizer are saved
//! settings; crop, zoom and rotation last for the file; flips, colors and delays last for this run;
//! the VR format is remembered for each file.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::audio_fx::{self, Channel};
use crate::history::Settings;
use crate::i18n::{tf, tr};
use crate::player::{Player, Track};
use crate::scrolled::scrolled;
use crate::sleep_timer::{self, Mode as Sleep};
use crate::theme::{self, ACCENT, TEXT, TEXT_2};
use crate::view::{View, ZOOM_STEP};
use crate::vr::{self, Format, Layout, Span};

const W: f32 = 520.0;
const H: f32 = 408.0;
const NAV_W: f32 = 118.0;

fn nav_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(22, 22, 24, 234)
}

fn body_bg() -> Color32 {
    theme::glass(230)
}

fn chip_bg() -> Color32 {
    Color32::from_white_alpha(16)
}

fn border() -> Color32 {
    Color32::from_white_alpha(32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
enum Page {
    Subtitles,
    SubStyle,
    Audio,
    Equalizer,
    #[default]
    Video,
    Enhance,
    Color,
    Vr,
    Timer,
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Crop {
    #[default]
    Off,
    /// Remove the black bars the detector finds.
    Auto,
    Ratio(f64),
}

const COLOR_PROPS: [(&str, &str); 5] =
    [("Brightness", "brightness"), ("Contrast", "contrast"), ("Saturation", "saturation"), ("Gamma", "gamma"), ("Hue", "hue")];

#[derive(Default)]
pub struct QuickPanel {
    pub open: bool,
    page: Page,
    /// Set on the frame the panel opens so the opening click isn't "outside".
    fresh: bool,
    subs: Vec<Track>,
    audio: Vec<Track>,
    hdr: bool,
    last_refresh: f64,
    /// A file is opening, when nothing may be asked of the player; set before each `show`.
    pub opening: bool,
    rotate: i64,
    hflip: bool,
    vflip: bool,
    colors: [i64; 5],
    sub_delay: f64,
    audio_delay: f64,
    pub crop: Crop,
    /// The playing file's format and field of view, set before each `show`.
    pub vr: Option<Format>,
    pub fov: i64,
    /// The sleep timer's choice and seconds left, set before each `show`.
    pub sleep: Sleep,
    pub sleep_left: Option<u64>,
}

#[derive(Default)]
pub struct Actions {
    pub settings_changed: bool,
    pub load_subtitle: bool,
    pub more_settings: bool,
    pub crop_changed: bool,
    /// Zoom change in mpv's log2 steps.
    pub zoom: Option<f64>,
    pub view_reset: bool,
    /// The user picked this VR format.
    pub vr: Option<Option<Format>>,
    /// The user picked this sleep timer.
    pub sleep: Option<Sleep>,
}

impl QuickPanel {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.fresh = self.open;
        self.last_refresh = f64::NEG_INFINITY;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// `stage` is the video area; the panel sits above the control bar.
    pub fn show(&mut self, ui: &mut egui::Ui, stage: Rect, bar_h: f32, player: &Player, s: &mut Settings, view: View) -> Actions {
        let mut out = Actions::default();
        if !self.open {
            return out;
        }
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        if !self.opening && now - self.last_refresh > 0.5 {
            self.subs = player.tracks("sub");
            self.audio = player.tracks("audio");
            self.hdr = player.is_hdr();
            self.last_refresh = now;
        }
        ctx.request_repaint_after_secs(0.5);

        let w = W.min(stage.width() - 32.0);
        let h = H.min(stage.height() - bar_h - 24.0);
        let panel = Rect::from_min_size(pos2(stage.right() - 16.0 - w, stage.bottom() - bar_h - 10.0 - h), vec2(w, h));
        // Blocks clicks from reaching the video/bar underneath.
        let _blocker = ui.interact(panel, ui.scope_id().with("qp_blocker"), Sense::click_and_drag());

        let p = ui.painter_at(panel.expand(2.0));
        p.rect_filled(panel, 18.0, body_bg());
        let nav = Rect::from_min_size(panel.min, vec2(NAV_W, panel.height()));
        p.rect_filled(nav, egui::CornerRadius { nw: 18, sw: 18, ne: 0, se: 0 }, nav_bg());
        p.line_segment([nav.right_top(), nav.right_bottom()], Stroke::new(0.5, Color32::from_white_alpha(22)));
        p.rect_stroke(panel, 18.0, theme::glass_stroke(), StrokeKind::Inside);

        // Nav
        let items = [(Page::Subtitles, tr("Subtitles")), (Page::SubStyle, tr("Styling")), (Page::Audio, tr("Audio")), (Page::Equalizer, tr("EQ")), (Page::Video, tr("Video")), (Page::Enhance, tr("Enhance")), (Page::Color, tr("Color")), (Page::Vr, tr("VR panorama")), (Page::Timer, tr("Timer"))];
        // Rows close up when the panel is too short for all of them.
        let step = ((nav.height() - 20.0) / items.len() as f32).min(40.0);
        let top = nav.center().y - items.len() as f32 * step / 2.0;
        for (i, (page, label)) in items.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(nav.left() + 8.0, top + i as f32 * step + 2.0), vec2(NAV_W - 16.0, (step - 4.0).max(24.0)));
            let resp = ui.interact(r, ui.scope_id().with(("qp_nav", i)), Sense::click());
            let on = self.page == page;
            if on {
                p.rect_filled(r, 10.0, Color32::from_white_alpha(34));
            } else if resp.hovered() {
                p.rect_filled(r, 10.0, Color32::from_white_alpha(14));
            }
            p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(13.0), if on { Color32::WHITE } else if resp.hovered() { TEXT } else { TEXT_2 });
            if resp.clicked() {
                self.page = page;
            }
            hover_hand(&ctx, &resp);
        }

        let body = Rect::from_min_max(pos2(nav.right() + 20.0, panel.top() + 16.0), pos2(panel.right() - 20.0, panel.bottom() - 16.0));
        let more_top = body.bottom() - 26.0;
        // A file with many tracks fills more than the panel.
        let place = Rect::from_min_max(body.min, pos2(body.right() + 12.0, more_top - 8.0));
        scrolled(ui, place, ("qp_page", self.page), |ui, at| {
            let p = ui.painter().clone();
            let body = Rect::from_min_size(at.min, body.size());
            let mut c = Cursor { ui, p: &p, body, y: body.top() + 6.0, ctx: ctx.clone() };
            self.draw_page(&mut c, player, s, view, &mut out);
            c.y
        });

        // Close. After the page, whose scroll bar comes near it.
        let x = Rect::from_center_size(pos2(panel.right() - 20.0, panel.top() + 20.0), vec2(24.0, 24.0));
        let xr = ui.interact(x, ui.scope_id().with("qp_close"), Sense::click());
        if xr.hovered() {
            p.circle_filled(x.center(), 12.0, Color32::from_white_alpha(18));
        }
        let xc = if xr.hovered() { Color32::WHITE } else { TEXT_2 };
        p.line_segment([x.center() + vec2(-5.0, -5.0), x.center() + vec2(5.0, 5.0)], Stroke::new(1.4, xc));
        p.line_segment([x.center() + vec2(-5.0, 5.0), x.center() + vec2(5.0, -5.0)], Stroke::new(1.4, xc));
        if xr.clicked() {
            self.open = false;
        }

        // "More settings" bottom-left of the body, styled like the other buttons.
        let font = FontId::proportional(12.0);
        let tw = p.layout_no_wrap(tr("More settings").to_string(), font.clone(), TEXT).size().x;
        let more = Rect::from_min_size(pos2(body.left(), more_top), vec2(tw + 46.0, 26.0));
        let mr = ui.interact(more, ui.scope_id().with("qp_more"), Sense::click());
        let hot = mr.hovered();
        p.rect_filled(more, 8.0, if hot { theme::accent_alpha(30) } else { chip_bg() });
        p.rect_stroke(more, 8.0, Stroke::new(1.0, if hot { theme::accent_alpha(130) } else { border() }), StrokeKind::Inside);
        let color = if hot { ACCENT } else { TEXT };
        crate::icons::draw(&p, crate::icons::Icon::Settings, pos2(more.left() + 18.0, more.center().y), 12.0, color);
        p.text(pos2(more.left() + 32.0, more.center().y), Align2::LEFT_CENTER, tr("More settings"), font, color);
        hover_hand(&ctx, &mr);
        if mr.clicked() {
            out.more_settings = true;
            self.open = false;
        }

        // Close on Esc or a click outside (except on the opening frame).
        let fresh = std::mem::take(&mut self.fresh);
        let clicked_outside = !fresh
            && ctx.input(|i| i.pointer.any_click())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|q| !panel.contains(q));
        if clicked_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = false;
        }
        out
    }

    // ---- Pages ---------------------------------------------------------

    fn draw_page(&mut self, c: &mut Cursor, player: &Player, s: &mut Settings, view: View, out: &mut Actions) {
        match self.page {
            Page::Subtitles => self.subtitles(c, player, s, out),
            Page::SubStyle => self.sub_style(c, player, s, out),
            Page::Audio => self.audio(c, player, s, out),
            Page::Equalizer => self.equalizer(c, s, out),
            Page::Video => self.video(c, player, s, out),
            Page::Enhance => self.enhance(c, s, view, out),
            Page::Color => self.color(c, player),
            Page::Vr => self.vr_page(c, player, out),
            Page::Timer => self.timer(c, out),
        }
    }

    fn subtitles(&mut self, c: &mut Cursor, player: &Player, s: &mut Settings, out: &mut Actions) {
        c.section(tr("Subtitle track"));
        let mut opts: Vec<(Option<i64>, String, bool)> = vec![(None, tr("Off").into(), !self.subs.iter().any(|t| t.selected))];
        opts.extend(self.subs.iter().map(|t| (Some(t.id), t.label.clone(), t.selected)));
        if let Some(i) = c.radios("qp_sid", &opts.iter().map(|o| (o.1.as_str(), o.2)).collect::<Vec<_>>()) {
            let v = opts[i].0.map_or("no".to_string(), |id| id.to_string());
            player.mpv.set_property_async("sid", &v);
            self.last_refresh = f64::NEG_INFINITY;
        }
        c.gap(4.0);
        if c.buttons("qp_subbtn", &[tr("Load file…")]) == Some(0) {
            out.load_subtitle = true;
        }
        c.gap(10.0);

        c.section(tr("Size|subtitle"));
        let sizes = [36u32, 46, 58, 72];
        let labels = [tr("Small"), tr("Medium"), tr("Large"), tr("Huge")];
        let cur: Vec<(&str, bool)> = labels.iter().zip(sizes).map(|(l, v)| (*l, s.sub_size == v)).collect();
        if let Some(i) = c.radios("qp_subsize", &cur) {
            s.sub_size = sizes[i];
            out.settings_changed = true;
        }
        c.gap(6.0);
        c.section(tr("Position"));
        let poss = [100u32, 95, 88];
        let labels = [tr("Bottom"), tr("Higher"), tr("Highest")];
        let cur: Vec<(&str, bool)> = labels.iter().zip(poss).map(|(l, v)| (*l, s.sub_pos == v)).collect();
        if let Some(i) = c.radios("qp_subpos", &cur) {
            s.sub_pos = poss[i];
            out.settings_changed = true;
        }
        c.gap(6.0);
        c.section(tr("Delay"));
        if let Some(d) = c.stepper("qp_subdelay", self.sub_delay, 0.5) {
            self.sub_delay = d;
            player.mpv.set_property_async("sub-delay", &format!("{d:.2}"));
        }
    }

    fn sub_style(&mut self, c: &mut Cursor, player: &Player, s: &mut Settings, out: &mut Actions) {
        c.section(tr("Second subtitle"));
        // mpv can't show one track twice, so the main track isn't offered.
        let tracks: Vec<&Track> = self.subs.iter().filter(|t| !t.selected).collect();
        let mut opts: Vec<(Option<i64>, &str, bool)> = vec![(None, tr("Off"), !tracks.iter().any(|t| t.secondary))];
        opts.extend(tracks.iter().map(|t| (Some(t.id), t.label.as_str(), t.secondary)));
        if let Some(i) = c.radios("qp_sid2", &opts.iter().map(|o| (o.1, o.2)).collect::<Vec<_>>()) {
            let v = opts[i].0.map_or("no".to_string(), |id| id.to_string());
            player.mpv.set_property_async("secondary-sid", &v);
            self.last_refresh = f64::NEG_INFINITY;
        }
        c.gap(4.0);

        c.section(tr("Font"));
        if let Some(v) = c.choice("qp_font", &[(tr("Default"), "default"), (tr("Sans"), "hei"), (tr("Serif"), "song"), (tr("Kai"), "kai")], s.sub_font.as_str()) {
            s.sub_font = v.to_string();
            out.settings_changed = true;
        }
        c.section(tr("Color|text"));
        let colors = [(tr("White"), "#FFFFFF"), (tr("Yellow"), "#FFE066"), (tr("Cyan"), "#7FE7FF"), (tr("Green"), "#9CFF8F")];
        if let Some(v) = c.choice("qp_color", &colors, s.sub_color.as_str()) {
            s.sub_color = v.to_string();
            out.settings_changed = true;
        }
        c.section(tr("Outline"));
        if let Some(v) = c.choice("qp_outline", &[(tr("Thin"), 1u32), (tr("Medium"), 2), (tr("Thick"), 4)], s.sub_outline) {
            s.sub_outline = v;
            out.settings_changed = true;
        }
        if c.toggle_row("qp_shadow", tr("Shadow"), s.sub_shadow) {
            s.sub_shadow = !s.sub_shadow;
            out.settings_changed = true;
        }
        c.gap(4.0);
        if c.toggle_row("qp_assforce", tr("Force on ASS"), s.sub_ass_force) {
            s.sub_ass_force = !s.sub_ass_force;
            out.settings_changed = true;
        }
    }

    fn audio(&mut self, c: &mut Cursor, player: &Player, s: &mut Settings, out: &mut Actions) {
        c.section(tr("Audio track"));
        if self.audio.is_empty() {
            c.note(tr("No audio track"));
        } else {
            let opts: Vec<(&str, bool)> = self.audio.iter().map(|t| (t.label.as_str(), t.selected)).collect();
            if let Some(i) = c.radios("qp_aid", &opts) {
                player.mpv.set_property_async("aid", &self.audio[i].id.to_string());
                self.last_refresh = f64::NEG_INFINITY;
            }
        }
        c.gap(4.0);
        c.section(tr("Channels"));
        let channels = [(tr("Stereo"), Channel::Stereo), (tr("Left|channel"), Channel::Left), (tr("Right|channel"), Channel::Right), (tr("Mix"), Channel::Mixed)];
        if let Some(v) = c.choice("qp_channel", &channels, s.audio_channel) {
            s.audio_channel = v;
            out.settings_changed = true;
        }
        c.gap(4.0);
        c.section(tr("Audio delay"));
        if let Some(d) = c.stepper("qp_adelay", self.audio_delay, 0.1) {
            self.audio_delay = d;
            player.mpv.set_property_async("audio-delay", &format!("{d:.2}"));
        }
        c.gap(10.0);
        c.section(tr("Volume"));
        let vol = player.state.volume.round();
        let labels = ["−5%", "+5%", if player.state.muted { tr("Unmute") } else { tr("Mute") }];
        c.note(&tf("Now {}%", &[&vol]));
        c.gap(2.0);
        match c.buttons("qp_vol", &labels) {
            Some(0) => player.set_volume(vol - 5.0),
            Some(1) => player.set_volume(vol + 5.0),
            Some(2) => player.toggle_mute(),
            _ => {}
        }
        c.gap(4.0);
        if c.toggle_row("qp_norm", tr("Normalize"), s.audio_norm) {
            s.audio_norm = !s.audio_norm;
            out.settings_changed = true;
        }
    }

    fn equalizer(&mut self, c: &mut Cursor, s: &mut Settings, out: &mut Actions) {
        c.section(tr("Preset"));
        let presets: Vec<(&str, bool)> = audio_fx::PRESETS.iter().map(|(l, g)| (tr(l), *g == s.eq)).collect();
        if let Some(i) = c.radios_cols("qp_eq_preset", &presets, audio_fx::PRESETS.len()) {
            s.eq = audio_fx::PRESETS[i].1;
            out.settings_changed = true;
        }
        c.gap(2.0);
        // Whole dB steps: each change restarts the audio filters.
        let scale = 100.0 / audio_fx::MAX_GAIN as f32;
        for (i, hz) in audio_fx::BANDS.iter().enumerate() {
            let label = if *hz >= 1000 { format!("{}k", hz / 1000) } else { hz.to_string() };
            let value = (s.eq[i] as f32 * scale).round() as i64;
            if let Some(v) = c.slider(("qp_eq", i), &label, value, format!("{:+} dB", s.eq[i])) {
                let db = (v as f32 / scale).round() as i32;
                if db != s.eq[i] {
                    s.eq[i] = db;
                    out.settings_changed = true;
                }
            }
        }
    }

    fn video(&mut self, c: &mut Cursor, player: &Player, s: &mut Settings, out: &mut Actions) {
        c.section(tr("Aspect ratio"));
        let opts = [(tr("Original|aspect"), "auto"), ("4:3", "4:3"), ("16:9", "16:9"), ("2.35:1", "2.35:1"), (tr("Stretch|window"), "stretch"), ("21:9", "21:9")];
        let cur: Vec<(&str, bool)> = opts.iter().map(|(l, v)| (*l, s.aspect == *v)).collect();
        if let Some(i) = c.radios_cols("qp_aspect", &cur, 4) {
            s.aspect = opts[i].1.to_string();
            out.settings_changed = true;
        }
        c.gap(10.0);
        c.section(tr("Rotate"));
        match c.buttons("qp_rot", &[tr("Left"), tr("Right")]) {
            Some(0) => self.set_rotate(player, self.rotate - 90),
            Some(1) => self.set_rotate(player, self.rotate + 90),
            _ => {}
        }
        c.gap(10.0);
        c.section(tr("Flip"));
        match c.buttons("qp_flip", &[tr("Horizontal"), tr("Vertical")]) {
            Some(0) => {
                self.hflip = !self.hflip;
                player.set_flip(self.hflip, self.vflip);
            }
            Some(1) => {
                self.vflip = !self.vflip;
                player.set_flip(self.hflip, self.vflip);
            }
            _ => {}
        }
        c.gap(12.0);
        if c.toggle_row("qp_hw", tr("Hardware"), s.hwdec) {
            s.hwdec = !s.hwdec;
            out.settings_changed = true;
        }
        c.gap(6.0);
        if c.toggle_row("qp_enh", tr("Enhance|quality"), s.enhance) {
            s.enhance = !s.enhance;
            out.settings_changed = true;
        }
        if c.reset_button("qp_vreset") {
            if s.aspect != "auto" {
                s.aspect = "auto".into();
                out.settings_changed = true;
            }
            self.set_rotate(player, 0);
            if self.hflip || self.vflip {
                self.hflip = false;
                self.vflip = false;
                player.set_flip(false, false);
            }
        }
    }

    fn vr_page(&mut self, c: &mut Cursor, player: &Player, out: &mut Actions) {
        c.section(tr("Panorama"));
        let spans = [(tr("Off"), None), ("180°", Some(Span::Half)), ("360°", Some(Span::Full))];
        if let Some(span) = c.choice("qp_vr_span", &spans, self.vr.map(|f| f.span)) {
            let (w, h) = (player.state.width, player.state.height);
            let layout = |span| self.vr.map_or_else(|| vr::layout_for(span, w, h), |f| f.layout);
            out.vr = Some(span.map(|span| Format { span, layout: layout(span) }));
        }
        let Some(format) = self.vr else {
            c.gap(8.0);
            c.note(tr("For 180° or 360° video. Leave off for ordinary videos."));
            return;
        };
        c.gap(10.0);
        c.section(tr("Layout"));
        let layouts = [(tr("Single|view"), Layout::Mono), (tr("Side by side"), Layout::SideBySide), (tr("Top and bottom"), Layout::TopBottom)];
        if let Some(layout) = c.choice("qp_vr_layout", &layouts, format.layout) {
            out.vr = Some(Some(Format { layout, ..format }));
        }
        c.gap(10.0);
        c.section(&tf("Field of view  {}°", &[&self.fov]));
        match c.buttons("qp_vr_view", &[tr("Zoom out"), tr("Zoom in"), tr("Recenter")]) {
            Some(0) => out.zoom = Some(-ZOOM_STEP),
            Some(1) => out.zoom = Some(ZOOM_STEP),
            Some(2) => out.view_reset = true,
            _ => {}
        }
        c.gap(8.0);
        c.note(tr("Drag to look around, scroll to zoom. Subtitles are hidden."));
    }

    fn enhance(&mut self, c: &mut Cursor, s: &mut Settings, view: View, out: &mut Actions) {
        // A panorama always uses the whole frame.
        if self.vr.is_none() {
            self.frame_area(c, view, out);
        }
        c.section(tr("HDR tone mapping"));
        if let Some(v) = c.choice("qp_tone", &[(tr("Auto"), "auto"), ("BT.2390", "bt.2390"), ("Hable", "hable"), ("Mobius", "mobius")], s.tone_mapping.as_str()) {
            s.tone_mapping = v.to_string();
            out.settings_changed = true;
        }
        c.note(if self.hdr { tr("This video is HDR") } else { tr("Not an HDR video, so this has no effect") });
        c.gap(6.0);
        if c.toggle_row("qp_interp", tr("Interpolate"), s.interpolation) {
            s.interpolation = !s.interpolation;
            out.settings_changed = true;
        }
        c.gap(4.0);
        if c.toggle_row("qp_frameless", tr("Frameless"), s.frameless) {
            s.frameless = !s.frameless;
            out.settings_changed = true;
        }
    }

    fn timer(&mut self, c: &mut Cursor, out: &mut Actions) {
        c.section(tr("Sleep timer"));
        let minutes: Vec<String> = sleep_timer::MINUTES.iter().map(|m| tf("{} min", &[m])).collect();
        let mut opts: Vec<(&str, Sleep)> = vec![(tr("Off|short"), Sleep::Off)];
        opts.extend(minutes.iter().zip(sleep_timer::MINUTES).map(|(l, m)| (l.as_str(), Sleep::Minutes(m))));
        opts.push((tr("End of this video"), Sleep::EndOfVideo));
        let cur: Vec<(&str, bool)> = opts.iter().map(|(l, v)| (*l, *v == self.sleep)).collect();
        if let Some(i) = c.radios_cols("qp_sleep", &cur, 3) {
            out.sleep = Some(opts[i].1);
        }
        c.gap(4.0);
        match (self.sleep, self.sleep_left) {
            (Sleep::Minutes(_), Some(left)) => c.note(&tf("Pauses in {}", &[&crate::app::fmt_time(left as f64)])),
            (Sleep::EndOfVideo, _) => c.note(tr("Pauses when this video ends, without going on to the next")),
            _ => c.note(tr("Pauses playback by itself after the time you pick")),
        }
    }

    fn frame_area(&mut self, c: &mut Cursor, view: View, out: &mut Actions) {
        c.section(tr("Crop"));
        let crops = [
            (tr("Off"), Crop::Off),
            (tr("Remove bars"), Crop::Auto),
            ("16:9", Crop::Ratio(16.0 / 9.0)),
            ("4:3", Crop::Ratio(4.0 / 3.0)),
            ("2.35:1", Crop::Ratio(2.35)),
            ("1:1", Crop::Ratio(1.0)),
        ];
        let cur: Vec<(&str, bool)> = crops.iter().map(|(l, v)| (*l, *v == self.crop)).collect();
        if let Some(i) = c.radios_cols("qp_crop", &cur, 3) {
            self.crop = crops[i].1;
            out.crop_changed = true;
        }
        c.gap(6.0);
        c.section(&tf("Zoom  {}%", &[&view.percent()]));
        match c.buttons("qp_zoom", &[tr("Zoom out"), tr("Zoom in"), tr("Reset|restore")]) {
            Some(0) => out.zoom = Some(-ZOOM_STEP),
            Some(1) => out.zoom = Some(ZOOM_STEP),
            Some(2) => out.view_reset = true,
            _ => {}
        }
        c.gap(6.0);
    }

    fn color(&mut self, c: &mut Cursor, player: &Player) {
        for (i, (label, prop)) in COLOR_PROPS.iter().enumerate() {
            if let Some(v) = c.slider(("qp_color", i), tr(label), self.colors[i], format!("{:+}", self.colors[i])) {
                self.colors[i] = v;
                player.mpv.set_property_async(prop, &v.to_string());
            }
            c.gap(8.0);
        }
        if c.reset_button("qp_creset") {
            for (i, (_, prop)) in COLOR_PROPS.iter().enumerate() {
                self.colors[i] = 0;
                player.mpv.set_property_async(prop, "0");
            }
        }
    }

    fn set_rotate(&mut self, player: &Player, deg: i64) {
        self.rotate = deg.rem_euclid(360);
        // Async: this also runs while a file opens, when a waiting call stalls.
        player.mpv.set_property_async("video-rotate", &self.rotate.to_string());
    }

    /// Rotation is for the file it was set on: the next one starts upright.
    pub fn reset_rotate(&mut self, player: &Player) {
        if self.rotate != 0 {
            self.set_rotate(player, 0);
        }
    }
}

// ---- Layout cursor and widgets ---------------------------------------------

struct Cursor<'a> {
    ui: &'a mut egui::Ui,
    p: &'a egui::Painter,
    body: Rect,
    y: f32,
    ctx: egui::Context,
}

impl Cursor<'_> {
    fn gap(&mut self, h: f32) {
        self.y += h;
    }

    fn section(&mut self, title: &str) {
        self.p.text(pos2(self.body.left(), self.y + 8.0), Align2::LEFT_CENTER, title, FontId::proportional(13.0), TEXT);
        self.y += 24.0;
    }

    fn note(&mut self, text: &str) {
        self.p.text(pos2(self.body.left(), self.y + 8.0), Align2::LEFT_CENTER, text, FontId::proportional(12.0), TEXT_2);
        self.y += 20.0;
    }

    /// Selectable pill chips laid out left-to-right, wrapping. Returns the clicked index.
    fn radios(&mut self, id: &str, opts: &[(&str, bool)]) -> Option<usize> {
        let mut x = self.body.left();
        let mut clicked = None;
        for (i, (label, on)) in opts.iter().enumerate() {
            let tw = self.p.layout_no_wrap(label.to_string(), FontId::proportional(12.5), TEXT).size().x;
            let w = (tw + 20.0).min(self.body.width());
            if x + w > self.body.right() && x > self.body.left() {
                x = self.body.left();
                self.y += 30.0;
            }
            if self.pill_chip((id, i), Rect::from_min_size(pos2(x, self.y), vec2(w, 24.0)), label, *on) {
                clicked = Some(i);
            }
            x += w + 6.0;
        }
        self.y += 30.0;
        clicked
    }

    /// Pill choices for a setting's possible values. Returns the clicked value.
    fn choice<T: Copy + PartialEq>(&mut self, id: &str, opts: &[(&str, T)], cur: T) -> Option<T> {
        let labels: Vec<(&str, bool)> = opts.iter().map(|(l, v)| (*l, *v == cur)).collect();
        self.radios(id, &labels).map(|i| opts[i].1)
    }

    /// macOS Control Center segmented grid inside a dark inset track.
    fn radios_cols(&mut self, id: &str, opts: &[(&str, bool)], cols: usize) -> Option<usize> {
        let rows = opts.len().div_ceil(cols);
        let pad = 3.0;
        let gap = 4.0;
        let cell_h = 24.0;
        let track_h = pad * 2.0 + rows as f32 * cell_h + (rows.saturating_sub(1) as f32) * gap;
        let track = Rect::from_min_size(pos2(self.body.left(), self.y), vec2(self.body.width(), track_h));
        self.p.rect_filled(track, 10.0, Color32::from_black_alpha(76));
        self.p.rect_stroke(track, 10.0, Stroke::new(0.5, Color32::from_white_alpha(22)), StrokeKind::Inside);

        let inner_w = track.width() - pad * 2.0;
        let col_w = (inner_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32;
        let mut clicked = None;
        for (i, (label, on)) in opts.iter().enumerate() {
            let x = track.left() + pad + (i % cols) as f32 * (col_w + gap);
            let y = track.top() + pad + (i / cols) as f32 * (cell_h + gap);
            if self.pill_chip((id, i), Rect::from_min_size(pos2(x, y), vec2(col_w, cell_h)), label, *on) {
                clicked = Some(i);
            }
        }
        self.y += track_h + 6.0;
        clicked
    }

    fn pill_chip(&mut self, id: impl std::hash::Hash + std::fmt::Debug, r: Rect, label: &str, on: bool) -> bool {
        let resp = self.ui.interact(r, self.ui.scope_id().with(id), Sense::click());
        let hot = resp.hovered();
        if on {
            self.p.rect_filled(r, 8.0, Color32::from_white_alpha(48));
            self.p.rect_stroke(r, 8.0, Stroke::new(0.5, Color32::from_white_alpha(64)), StrokeKind::Inside);
        } else {
            self.p.rect_filled(r, 8.0, if hot { Color32::from_white_alpha(26) } else { chip_bg() });
            self.p.rect_stroke(r, 8.0, Stroke::new(0.5, if hot { border() } else { Color32::from_white_alpha(16) }), StrokeKind::Inside);
        }
        let c = if on { Color32::WHITE } else if hot { TEXT } else { TEXT_2 };
        self.p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.5), c);
        hover_hand(&self.ctx, &resp);
        resp.clicked()
    }

    /// Pill action buttons in a row.
    fn buttons(&mut self, id: &str, labels: &[&str]) -> Option<usize> {
        let mut x = self.body.left();
        let mut clicked = None;
        let gap = 10.0;
        let n = labels.len() as f32;
        let fit = (self.body.width() - gap * (n - 1.0)) / n;
        for (i, label) in labels.iter().enumerate() {
            let tw = self.p.layout_no_wrap(label.to_string(), FontId::proportional(12.5), TEXT).size().x;
            let w = (tw + 28.0).max(96.0).min(fit);
            let r = Rect::from_min_size(pos2(x, self.y), vec2(w, 28.0));
            let resp = self.ui.interact(r, self.ui.scope_id().with((id, i)), Sense::click());
            let hot = resp.hovered();
            self.p.rect_filled(r, 8.0, if hot { theme::accent_alpha(30) } else { chip_bg() });
            self.p.rect_stroke(r, 8.0, Stroke::new(1.0, if hot { theme::accent_alpha(130) } else { border() }), StrokeKind::Inside);
            self.p.text(r.center(), Align2::CENTER_CENTER, *label, FontId::proportional(12.5), if hot { ACCENT } else { TEXT });
            hover_hand(&self.ctx, &resp);
            if resp.clicked() {
                clicked = Some(i);
            }
            x = r.right() + gap;
        }
        self.y += 34.0;
        clicked
    }

    /// macOS Control Center inset row: label on left, right-aligned Apple Green switch.
    fn toggle_row(&mut self, id: &str, label: &str, on: bool) -> bool {
        let row = Rect::from_min_size(pos2(self.body.left(), self.y), vec2(self.body.width(), 32.0));
        self.p.rect_filled(row, 10.0, Color32::from_white_alpha(14));
        self.p.rect_stroke(row, 10.0, Stroke::new(0.5, Color32::from_white_alpha(20)), StrokeKind::Inside);
        let cy = row.center().y;
        self.p.text(pos2(row.left() + 12.0, cy), Align2::LEFT_CENTER, label, FontId::proportional(12.5), TEXT);
        let r = Rect::from_center_size(pos2(row.right() - 28.0, cy), vec2(38.0, 22.0));
        let resp = self.ui.interact(r.expand(4.0), self.ui.scope_id().with(id), Sense::click());
        let t = self.ctx.animate_bool_with_time(self.ui.scope_id().with((id, "anim")), on, 0.12);
        let track = Color32::from_white_alpha(40).lerp_to_gamma(Color32::from_rgb(0x30, 0xD1, 0x58), t);
        self.p.rect_filled(r, 11.0, track);
        self.p.circle_filled(pos2(r.left() + 11.0 + t * (r.width() - 22.0), cy), 8.5, Color32::WHITE);
        hover_hand(&self.ctx, &resp);
        self.y += 38.0;
        resp.clicked()
    }

    /// "− value +  Reset" for a delay in seconds. Returns the new value.
    fn stepper(&mut self, id: &str, value: f64, step: f64) -> Option<f64> {
        let mut out = None;
        let cy = self.y + 14.0;
        let mut x = self.body.left();
        for (i, label) in ["−", "+"].iter().enumerate() {
            if i == 1 {
                let txt = tf("{} s", &[&format!("{value:+.1}")]);
                self.p.text(pos2(x + 38.0, cy), Align2::CENTER_CENTER, txt, FontId::monospace(12.5), TEXT);
                x += 76.0;
            }
            let r = Rect::from_min_size(pos2(x, cy - 13.0), vec2(34.0, 26.0));
            let resp = self.ui.interact(r, self.ui.scope_id().with((id, i)), Sense::click());
            let hot = resp.hovered();
            self.p.rect_filled(r, 7.0, if hot { theme::accent_alpha(30) } else { chip_bg() });
            self.p.rect_stroke(r, 7.0, Stroke::new(1.0, if hot { theme::accent_alpha(130) } else { border() }), StrokeKind::Inside);
            self.p.text(r.center(), Align2::CENTER_CENTER, *label, FontId::proportional(15.0), if hot { ACCENT } else { TEXT });
            hover_hand(&self.ctx, &resp);
            if resp.clicked() {
                let v = if i == 0 { value - step } else { value + step };
                out = Some((v * 100.0).round() / 100.0);
            }
            x = r.right();
        }
        let reset = Rect::from_min_size(pos2(x + 16.0, cy - 11.0), vec2(46.0, 22.0));
        let rr = self.ui.interact(reset, self.ui.scope_id().with((id, "reset")), Sense::click());
        self.p.text(reset.left_center(), Align2::LEFT_CENTER, tr("Reset"), FontId::proportional(12.0), if rr.hovered() { ACCENT } else { TEXT_2 });
        hover_hand(&self.ctx, &rr);
        if rr.clicked() {
            out = Some(0.0);
        }
        self.y += 32.0;
        out
    }

    /// Labeled slider for -100..=100. Returns the new value while dragging.
    fn slider(&mut self, id: impl std::hash::Hash + std::fmt::Debug + Copy, label: &str, value: i64, text: String) -> Option<i64> {
        let cy = self.y + 12.0;
        self.p.text(pos2(self.body.left(), cy), Align2::LEFT_CENTER, label, FontId::proportional(12.5), TEXT_2);
        let track = Rect::from_min_max(pos2(self.body.left() + 64.0, cy - 10.0), pos2(self.body.right() - 50.0, cy + 10.0));
        let resp = self.ui.interact(track, self.ui.scope_id().with(id), Sense::click_and_drag());
        let f = (value + 100) as f32 / 200.0;
        let mid = track.center().x;
        let kx = track.left() + f * track.width();
        self.p.rect_filled(Rect::from_min_max(pos2(track.left(), cy - 2.0), pos2(track.right(), cy + 2.0)), 2.0, Color32::from_white_alpha(38));
        if (kx - mid).abs() > 0.5 {
            self.p.rect_filled(Rect::from_min_max(pos2(mid.min(kx), cy - 2.0), pos2(mid.max(kx), cy + 2.0)), 2.0, Color32::from_white_alpha(220));
        }
        self.p.line_segment([pos2(mid, cy - 5.0), pos2(mid, cy + 5.0)], Stroke::new(1.0, Color32::from_white_alpha(64)));
        self.p.circle_filled(pos2(kx, cy), 6.5, Color32::WHITE);
        self.p.circle_stroke(pos2(kx, cy), 6.5, Stroke::new(0.5, Color32::from_black_alpha(90)));
        self.p.text(pos2(self.body.right(), cy), Align2::RIGHT_CENTER, text, FontId::monospace(11.5), if value != 0 { TEXT } else { TEXT_2 });
        hover_hand(&self.ctx, &resp);
        self.y += 26.0;
        if let Some(pos) = resp.interact_pointer_pos()
            && (resp.dragged() || resp.clicked()) {
                let f = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
                let v = (f * 200.0 - 100.0).round() as i64;
                // Snap to 0 near the middle so it's easy to get back to neutral.
                let v = if v.abs() <= 3 { 0 } else { v };
                return (v != value).then_some(v);
            }
        None
    }

    /// "⟳ Reset" pill at the bottom-right. Returns true when clicked.
    fn reset_button(&mut self, id: &str) -> bool {
        let r = Rect::from_min_size(pos2(self.body.right() - 72.0, self.body.bottom() - 25.0), vec2(72.0, 24.0));
        let resp = self.ui.interact(r, self.ui.scope_id().with(id), Sense::click());
        let hot = resp.hovered();
        self.p.rect_filled(r, 12.0, if hot { theme::accent_alpha(30) } else { chip_bg() });
        self.p.rect_stroke(r, 12.0, Stroke::new(1.0, if hot { theme::accent_alpha(120) } else { border() }), StrokeKind::Inside);
        let c = if hot { ACCENT } else { TEXT_2 };
        let ic = pos2(r.left() + 14.0, r.center().y);
        // Circular arrow.
        let pts: Vec<Pos2> = (0..=14)
            .map(|i| {
                let a = 0.6 + i as f32 / 14.0 * 5.0;
                pos2(ic.x + 5.0 * a.cos(), ic.y + 5.0 * a.sin())
            })
            .collect();
        let end = pts[0];
        self.p.add(egui::Shape::line(pts, Stroke::new(1.4, c)));
        self.p.add(egui::Shape::convex_polygon(vec![end + vec2(3.0, -1.8), end + vec2(-1.8, -3.0), end + vec2(0.4, 2.5)], c, Stroke::NONE));
        self.p.text(pos2(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, tr("Reset"), FontId::proportional(12.0), c);
        hover_hand(&self.ctx, &resp);
        resp.clicked()
    }
}

fn hover_hand(ctx: &egui::Context, resp: &egui::Response) {
    if resp.hovered() {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
}
