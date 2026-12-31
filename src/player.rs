//! Playback state and commands, on top of [`crate::mpv::Mpv`].

use std::cell::{Cell, RefCell};

use crate::mpv::{Event, Format, Mpv, PropValue};
use crate::i18n::{tf, tr};

/// Startup volume (percent). mpv defaults to 100, which is loud on most setups.
const DEFAULT_VOLUME: f64 = 60.0;
pub const MAX_VOLUME: f64 = 150.0;

pub const SPEEDS: [f64; 11] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];
const FINE_SPEED_STEP: f64 = 0.05;

/// The next preset above (`dir` > 0) or below `cur`, even if `cur` was set
/// between presets by the fine control.
fn next_speed(cur: f64, dir: i32) -> f64 {
    let found = if dir > 0 {
        SPEEDS.iter().find(|s| **s > cur + 0.001)
    } else {
        SPEEDS.iter().rev().find(|s| **s < cur - 0.001)
    };
    found.copied().unwrap_or(cur)
}

/// `cur` plus `steps` fine steps, on a clean multiple of the step and within
/// the presets' range.
fn fine_speed(cur: f64, steps: i32) -> f64 {
    let target = cur + steps as f64 * FINE_SPEED_STEP;
    let snapped = (target / FINE_SPEED_STEP).round() * FINE_SPEED_STEP;
    snapped.clamp(SPEEDS[0], SPEEDS[SPEEDS.len() - 1])
}

#[derive(Debug, Default, Clone)]
pub struct State {
    pub idle: bool,
    pub paused: bool,
    pub position: f64,
    pub duration: f64,
    pub cached_until: f64,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub title: String,
    pub path: String,
    pub codec: String,
    pub hwdec: String,
    pub width: i64,
    pub height: i64,
    pub eof: bool,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: i64,
    pub label: String,
    /// Showing as the main track.
    pub selected: bool,
    /// Showing as the second subtitle.
    pub secondary: bool,
}

/// mpv font name for a `Settings::sub_font` choice.
fn sub_font_name(choice: &str) -> &'static str {
    let mac = cfg!(target_os = "macos");
    match choice {
        "hei" if mac => "PingFang SC",
        "hei" => "Microsoft YaHei",
        "song" if mac => "Songti SC",
        "song" => "SimSun",
        "kai" if mac => "Kaiti SC",
        "kai" => "KaiTi",
        _ => "sans-serif",
    }
}

fn language_name(code: &str) -> String {
    match code.to_lowercase().as_str() {
        "chi" | "zho" | "zh" | "chs" | "sc" | "zh-hans" | "zh-cn" => tr("Chinese").into(),
        "cht" | "tc" | "zh-hant" | "zh-tw" | "zh-hk" => tr("Traditional Chinese").into(),
        "eng" | "en" => tr("English").into(),
        "jpn" | "ja" => tr("Japanese").into(),
        "kor" | "ko" => tr("Korean").into(),
        other => other.to_string(),
    }
}

/// What happened to the player, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// A file opened.
    Loaded,
    /// A file closed: another one takes over, or it was stopped.
    Closed,
    /// The file last opened couldn't be opened or played on; why, in mpv's words.
    Failed(String),
    /// Whether a screenshot was saved.
    Screenshot(bool),
    /// Whether every subtitle file asked for was loaded.
    Subtitles(bool),
}

/// Ids of requests whose outcome matters.
const SCREENSHOT: u64 = 1;
const SUBTITLES: u64 = 2;
const OPEN: u64 = 3;

/// Requests that haven't been answered yet.
#[derive(Default)]
struct Waiting {
    opens: Cell<u32>,
    subtitles: Cell<u32>,
    /// One of the subtitle files being loaded already failed.
    subtitle_failed: Cell<bool>,
}

impl Waiting {
    fn signal(&self, ev: Event) -> Option<Signal> {
        match ev {
            Event::FileLoaded => Some(Signal::Loaded),
            // Another file has been asked for since: that one isn't to blame.
            Event::EndFile { error: Some(err) } if self.opens.get() == 0 => Some(Signal::Failed(err)),
            Event::EndFile { .. } => Some(Signal::Closed),
            Event::Reply { id: SCREENSHOT, ok } => Some(Signal::Screenshot(ok)),
            Event::Reply { id: SUBTITLES, ok } => {
                self.subtitles.set(self.subtitles.get().saturating_sub(1));
                let failed = self.subtitle_failed.get() || !ok;
                self.subtitle_failed.set(failed && self.subtitles.get() > 0);
                (self.subtitles.get() == 0).then_some(Signal::Subtitles(!failed))
            }
            Event::Reply { id: OPEN, .. } => {
                self.opens.set(self.opens.get().saturating_sub(1));
                None
            }
            Event::Reply { .. } | Event::PropertyChange { .. } | Event::Shutdown => None,
        }
    }
}

/// While a file opens, mpv's core waits for this window to draw, so nothing
/// here waits for the core, except where a comment says when it's safe.
pub struct Player {
    pub mpv: Mpv,
    pub state: State,
    waiting: Waiting,
    /// The `af` value last set. Setting it restarts the audio filters, which
    /// is audible, so unrelated settings changes mustn't touch it.
    audio_filter: RefCell<String>,
    /// Interpolation as last applied, for the same reason.
    interpolation: Cell<bool>,
    /// The hardware decoding setting; see `apply_hwdec`.
    hwdec: Cell<bool>,
    /// mpv's `hwdec` as last set.
    hwdec_mode: Cell<&'static str>,
    panorama: Cell<bool>,
    /// mpv's own values for what [`FAST_PANORAMA`] replaces.
    usual_quality: Vec<(&'static str, String)>,
    /// Horizontal and vertical flip.
    flip: Cell<(bool, bool)>,
}

/// mpv's `vf` value for a flip.
fn flip_filters(horizontal: bool, vertical: bool) -> String {
    let filters = [horizontal.then_some("hflip"), vertical.then_some("vflip")];
    filters.into_iter().flatten().collect::<Vec<_>>().join(",")
}

/// mpv's settings for a panorama, close to its own `fast` profile.
const FAST_PANORAMA: [(&str, &str); 9] = [
    ("deband", "no"),
    ("scale", "bilinear"),
    ("dscale", "bilinear"),
    ("cscale", "bilinear"),
    ("dither-depth", "no"),
    ("correct-downscaling", "no"),
    ("linear-downscaling", "no"),
    ("sigmoid-upscaling", "no"),
    ("hdr-compute-peak", "no"),
];

/// Video filters run on the CPU and do nothing to frames held on the GPU, not
/// even report an error. Flipping therefore needs the copy-back mode, which
/// still decodes on the GPU but costs more, so it's only used while flipped.
fn hwdec_mode(enabled: bool, flipped: bool) -> &'static str {
    match (enabled, flipped) {
        (false, _) => "no",
        (true, true) => "auto-copy-safe",
        (true, false) => "auto-safe",
    }
}

impl Player {
    pub fn new() -> Result<Self, String> {
        let mpv = Mpv::new(&[
            ("vo", "libmpv"),
            // By default mpv hands over each frame early and makes the render
            // call wait for its time. That call is on the UI thread: at 24 fps
            // it left almost no time to scroll or react to the pointer.
            ("video-timing-offset", "0"),
            ("hwdec", "auto-safe"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("terminal", "no"),
            ("config", "no"),
            ("volume", &DEFAULT_VOLUME.to_string()),
            ("volume-max", &MAX_VOLUME.to_string()),
            // mpv's default: cache network streams, read local files directly
            // (forcing the cache on local files only cost memory).
            ("cache", "auto"),
            ("demuxer-max-bytes", "50MiB"),
            ("demuxer-max-back-bytes", "20MiB"),
            ("sub-auto", "fuzzy"),
            ("screenshot-directory", "~~desktop/"),
        ])?;

        for (name, fmt) in [
            ("idle-active", Format::Flag),
            ("pause", Format::Flag),
            ("time-pos", Format::Double),
            ("duration", Format::Double),
            ("demuxer-cache-time", Format::Double),
            ("volume", Format::Double),
            ("mute", Format::Flag),
            ("speed", Format::Double),
            ("media-title", Format::Str),
            ("path", Format::Str),
            ("video-format", Format::Str),
            ("hwdec-current", Format::Str),
            ("width", Format::Int),
            ("height", Format::Int),
            ("eof-reached", Format::Flag),
        ] {
            mpv.observe(name, fmt);
        }

        // Nothing is open yet, so reading doesn't wait.
        let usual_quality = FAST_PANORAMA.iter().filter_map(|(k, _)| Some((*k, mpv.get_string(k)?))).collect();
        Ok(Self {
            mpv,
            waiting: Waiting::default(),
            state: State { idle: true, volume: DEFAULT_VOLUME, speed: 1.0, ..Default::default() },
            audio_filter: Default::default(),
            interpolation: Default::default(),
            hwdec: Cell::new(true),
            hwdec_mode: Cell::new(hwdec_mode(true, false)),
            panorama: Cell::new(false),
            usual_quality,
            flip: Default::default(),
        })
    }

    /// Applies queued property changes to [`State`] and returns what else
    /// happened, in order.
    pub fn pump(&mut self) -> Vec<Signal> {
        let mut signals = Vec::new();
        for ev in self.mpv.poll_events() {
            match ev {
                Event::PropertyChange { name, value } => self.apply(&name, value),
                other => signals.extend(self.waiting.signal(other)),
            }
        }
        signals
    }

    fn apply(&mut self, name: &str, v: PropValue) {
        let s = &mut self.state;
        match (name, v) {
            ("idle-active", PropValue::Flag(b)) => s.idle = b,
            ("pause", PropValue::Flag(b)) => s.paused = b,
            ("time-pos", PropValue::Double(d)) => s.position = d,
            ("time-pos", PropValue::None) => s.position = 0.0,
            ("duration", PropValue::Double(d)) => s.duration = d,
            ("duration", PropValue::None) => s.duration = 0.0,
            ("demuxer-cache-time", PropValue::Double(d)) => s.cached_until = d,
            ("demuxer-cache-time", PropValue::None) => s.cached_until = 0.0,
            ("volume", PropValue::Double(d)) => s.volume = d,
            ("mute", PropValue::Flag(b)) => s.muted = b,
            ("speed", PropValue::Double(d)) => s.speed = d,
            ("media-title", PropValue::Str(t)) => s.title = t,
            ("media-title", PropValue::None) => s.title.clear(),
            ("path", PropValue::Str(t)) => s.path = t,
            ("path", PropValue::None) => s.path.clear(),
            ("video-format", PropValue::Str(t)) => s.codec = t.to_uppercase(),
            ("video-format", PropValue::None) => s.codec.clear(),
            ("hwdec-current", PropValue::Str(t)) => {
                s.hwdec = if t == "no" { String::new() } else { t }
            }
            ("hwdec-current", PropValue::None) => s.hwdec.clear(),
            ("width", PropValue::Int(i)) => s.width = i,
            ("width", PropValue::None) => s.width = 0,
            ("height", PropValue::Int(i)) => s.height = i,
            ("height", PropValue::None) => s.height = 0,
            ("eof-reached", PropValue::Flag(b)) => s.eof = b,
            _ => {}
        }
    }

    // ---- Commands ----

    pub fn open(&self, path: &str) {
        self.waiting.opens.set(self.waiting.opens.get() + 1);
        self.mpv.request(OPEN, &["loadfile", path, "replace"]);
        self.mpv.set_property_async("pause", "no");
    }

    pub fn toggle_pause(&self) {
        if self.state.eof {
            // Restart from the beginning once the file has ended.
            self.play();
        } else {
            self.mpv.set_flag("pause", !self.state.paused);
        }
    }

    /// Plays on, from the beginning if the file has ended.
    pub fn play(&self) {
        if self.state.eof {
            self.seek_to(0.0, true);
        }
        self.mpv.set_flag("pause", false);
    }

    pub fn seek_to(&self, secs: f64, exact: bool) {
        let t = format!("{:.3}", secs.max(0.0));
        let flags = if exact { "absolute+exact" } else { "absolute+keyframes" };
        self.mpv.command_async(&["seek", &t, flags]);
    }

    pub fn seek_by(&self, delta: f64) {
        self.mpv.command_async(&["seek", &format!("{delta}"), "relative+exact"]);
    }

    pub fn set_volume(&self, v: f64) {
        self.mpv.set_double("volume", v.clamp(0.0, MAX_VOLUME));
        if self.state.muted {
            self.mpv.set_flag("mute", false);
        }
    }

    /// Sets volume without unmuting (used when switching audio devices).
    pub fn restore_volume(&self, v: f64) {
        self.mpv.set_double("volume", v.clamp(0.0, MAX_VOLUME));
    }

    pub fn toggle_mute(&self) {
        self.mpv.set_flag("mute", !self.state.muted);
    }

    pub fn set_speed(&self, s: f64) {
        self.mpv.set_double("speed", s);
    }

    /// Steps through [`SPEEDS`]; `dir` is +1 or -1.
    pub fn step_speed(&self, dir: i32) -> f64 {
        let next = next_speed(self.state.speed, dir);
        self.set_speed(next);
        next
    }

    /// Nudges the speed by [`FINE_SPEED_STEP`]; `dir` is +1 or -1.
    pub fn nudge_speed(&self, dir: i32) -> f64 {
        let next = fine_speed(self.state.speed, dir);
        self.set_speed(next);
        next
    }

    /// Steps one frame and leaves playback paused.
    pub fn frame_step(&self, forward: bool) {
        self.mpv.command_async(&[if forward { "frame-step" } else { "frame-back-step" }]);
    }

    /// Sets or clears mpv's A-B loop points.
    pub fn set_ab_loop(&self, ab: crate::ab_loop::AbLoop) {
        let value = |t: Option<f64>| t.map_or("no".to_string(), |t| format!("{t:.3}"));
        self.mpv.set_property_async("ab-loop-a", &value(ab.a));
        self.mpv.set_property_async("ab-loop-b", &value(ab.b));
    }

    pub fn cycle_subtitles(&self) {
        self.mpv.command_async(&["cycle", "sub"]);
    }

    /// Loads subtitle files and shows the last one; [`Signal::Subtitles`]
    /// says how that went.
    pub fn load_subtitles(&self, files: &[String]) {
        for file in files {
            self.waiting.subtitles.set(self.waiting.subtitles.get() + 1);
            self.mpv.request(SUBTITLES, &["sub-add", file, "select"]);
        }
    }

    /// A panorama must fill the whole frame, whatever the aspect setting.
    fn apply_aspect(&self, aspect: &str) {
        let (keep, ratio) = match aspect {
            _ if self.panorama.get() => ("no", "-1"),
            "stretch" => ("no", "-1"),
            "auto" | "" => ("yes", "-1"),
            ratio => ("yes", ratio),
        };
        self.mpv.set_property_async("keepaspect", keep);
        self.mpv.set_property_async("video-aspect-override", ratio);
    }

    /// mpv draws subtitles into the frame, where a panorama would bend them
    /// out of view, so they're hidden. mpv also works on far more pixels than
    /// usual here, so the costly processing is off until the panorama ends.
    pub fn set_panorama(&self, on: bool, s: &crate::history::Settings) {
        if on == self.panorama.replace(on) {
            return;
        }
        let m = &self.mpv;
        if on {
            for (k, v) in FAST_PANORAMA {
                m.set_property_async(k, v);
            }
        } else {
            for (k, v) in &self.usual_quality {
                m.set_property_async(k, v);
            }
        }
        self.apply_settings(s);
        let subtitles = if on { "no" } else { "yes" };
        self.mpv.set_property_async("sub-visibility", subtitles);
        self.mpv.set_property_async("secondary-sub-visibility", subtitles);
    }

    /// Pushes the user's video/subtitle preferences to mpv. Safe to call at
    /// any time; most take effect immediately, sub-auto/slang on the next file.
    pub fn apply_settings(&self, s: &crate::history::Settings) {
        let m = &self.mpv;
        self.hwdec.set(s.hwdec);
        self.apply_hwdec();
        self.apply_aspect(&s.aspect);
        // Enhance quality: debanding plus a sharper (heavier) upscaler.
        if !self.panorama.get() {
            m.set_property_async("deband", if s.enhance { "yes" } else { "no" });
            m.set_property_async("scale", if s.enhance { "ewa_lanczossharp" } else { "lanczos" });
            m.set_property_async("cscale", if s.enhance { "ewa_lanczossharp" } else { "bilinear" });
        }
        m.set_property_async("tone-mapping", &s.tone_mapping);
        self.set_interpolation(s.interpolation && !self.panorama.get());
        m.set_property_async("sub-auto", if s.sub_auto { "fuzzy" } else { "no" });
        m.set_property_async("sub-font-size", &s.sub_size.to_string());
        m.set_property_async("sub-pos", &s.sub_pos.to_string());
        m.set_property_async("sub-font", sub_font_name(&s.sub_font));
        m.set_property_async("sub-color", &s.sub_color);
        m.set_property_async("sub-outline-size", &s.sub_outline.to_string());
        m.set_property_async("sub-shadow-offset", if s.sub_shadow { "2" } else { "0" });
        m.set_property_async("sub-ass-override", if s.sub_ass_force { "force" } else { "scale" });
        let slang = match s.sub_lang.as_str() {
            "zh" => "chi,zho,zh,chs,cht,sc,tc,zh-Hans,zh-Hant,zh-CN,zh-TW",
            "en" => "eng,en",
            _ => "",
        };
        m.set_property_async("slang", slang);
        let af = crate::audio_fx::filter_graph(s.audio_norm, &s.eq, s.audio_channel);
        if af != *self.audio_filter.borrow() {
            m.set_property_async("af", &af);
            *self.audio_filter.borrow_mut() = af;
        }
    }

    /// The render API doesn't tell mpv the display's refresh rate, and without
    /// one `interpolation=yes` silently does nothing. 60 is a starting point;
    /// `sync_refresh` corrects it from mpv's own measurement.
    fn set_interpolation(&self, on: bool) {
        if on == self.interpolation.replace(on) {
            return;
        }
        let m = &self.mpv;
        m.set_property_async("display-fps-override", if on { "60" } else { "0" });
        m.set_property_async("tscale", "oversample");
        m.set_property_async("video-sync", if on { "display-resample" } else { "audio" });
        m.set_property_async("interpolation", if on { "yes" } else { "no" });
    }

    /// Keeps interpolation on the rate of the display the window is on. A
    /// wrong rate makes frames miss their slot steadily, so this is needed
    /// after the window moves to another monitor too. Waits for the core:
    /// not while a file opens.
    pub fn sync_refresh(&self) {
        if !self.interpolation.get() || self.state.idle || self.state.paused || self.state.eof {
            return;
        }
        let measured = self.mpv.get_string("estimated-display-fps").and_then(|v| v.parse::<f64>().ok());
        let current = self.mpv.get_string("display-fps-override").and_then(|v| v.parse::<f64>().ok());
        if let (Some(measured), Some(current)) = (measured, current)
            && measured.is_finite()
            && measured >= 40.0
        {
            let rate = crate::view::nearest_refresh(measured);
            if rate != current {
                self.mpv.set_double("display-fps-override", rate);
            }
        }
    }

    fn apply_hwdec(&self) {
        let (h, v) = self.flip.get();
        let mode = hwdec_mode(self.hwdec.get(), h || v);
        // Setting it restarts the decoder, so leave it alone when unchanged.
        if self.hwdec_mode.replace(mode) != mode {
            self.mpv.set_property_async("hwdec", mode);
        }
    }

    pub fn set_flip(&self, horizontal: bool, vertical: bool) {
        self.flip.set((horizontal, vertical));
        self.apply_hwdec();
        self.mpv.set_property_async("vf", &flip_filters(horizontal, vertical));
    }

    pub fn set_view(&self, v: crate::view::View) {
        self.mpv.set_property_async("video-zoom", &v.zoom.to_string());
        self.mpv.set_property_async("video-pan-x", &v.pan_x.to_string());
        self.mpv.set_property_async("video-pan-y", &v.pan_y.to_string());
    }

    /// Enlarges the video to fill its area, cropping the black bars, or fits it back.
    pub fn set_fill(&self, on: bool) {
        self.mpv.set_double("panscan", if on { 1.0 } else { 0.0 });
    }

    /// `area` is in mpv's `WxH+X+Y` form; None shows the whole frame.
    pub fn set_crop(&self, area: Option<&str>) {
        self.mpv.set_property_async("video-crop", area.unwrap_or(""));
    }

    /// Waits for the core: not while a file opens.
    pub fn is_hdr(&self) -> bool {
        matches!(self.mpv.get_string("video-params/gamma").as_deref(), Some("pq" | "hlg"))
    }

    /// Tracks of one kind ("video", "audio" or "sub") from mpv's track list.
    /// Waits for the core: not while a file opens.
    pub fn tracks(&self, kind: &str) -> Vec<Track> {
        let m = &self.mpv;
        let n: usize = m.get_string("track-list/count").and_then(|c| c.parse().ok()).unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..n {
            let get = |k: &str| m.get_string(&format!("track-list/{i}/{k}"));
            if get("type").as_deref() != Some(kind) {
                continue;
            }
            let Some(id) = get("id").and_then(|v| v.parse().ok()) else { continue };
            let lang = get("lang").unwrap_or_default();
            let title = get("title").unwrap_or_default();
            let external = get("external").as_deref() == Some("yes");
            // External files get a title like "en.srt"; prefer the language.
            let mut label = if !lang.is_empty() && (external || title.is_empty()) {
                language_name(&lang)
            } else if !title.is_empty() {
                title
            } else {
                tf("Track {}", &[&id])
            };
            if external {
                label.push_str(tr(" (external)"));
            }
            let selected = get("selected").as_deref() == Some("yes");
            let secondary = selected && get("main-selection").as_deref() == Some("1");
            out.push(Track { id, label, selected: selected && !secondary, secondary });
        }
        out
    }

    /// The chapters of the loaded file, in order. Waits for the core: not
    /// while a file opens.
    pub fn chapters(&self) -> Vec<crate::marks::Chapter> {
        let m = &self.mpv;
        let n: usize = m.get_string("chapter-list/count").and_then(|c| c.parse().ok()).unwrap_or(0);
        (0..n)
            .filter_map(|i| {
                let time = m.get_string(&format!("chapter-list/{i}/time"))?.parse().ok()?;
                let title = m.get_string(&format!("chapter-list/{i}/title")).filter(|t| !t.is_empty());
                Some(crate::marks::Chapter { time, title: title.unwrap_or_else(|| tf("Chapter {}", &[&(i + 1)])) })
            })
            .collect()
    }

    pub fn stop(&self) {
        self.mpv.command_async(&["stop"]);
    }

    /// On exit: returns once the file is let go of.
    pub fn stop_and_wait(&self) {
        let _ = self.mpv.command(&["stop"]);
    }

    /// [`Signal::Screenshot`] says whether it was saved.
    pub fn screenshot(&self) {
        self.mpv.request(SCREENSHOT, &["screenshot", "video"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_counts_only_for_the_file_asked_for_last() {
        let failed = || Event::EndFile { error: Some("loading failed".into()) };
        let waiting = Waiting::default();
        waiting.opens.set(1);
        assert_eq!(waiting.signal(Event::Reply { id: OPEN, ok: true }), None);
        assert_eq!(waiting.signal(failed()), Some(Signal::Failed("loading failed".into())));
        assert_eq!(waiting.signal(Event::EndFile { error: None }), Some(Signal::Closed));
        // The next one was asked for before the last one gave up.
        waiting.opens.set(1);
        assert_eq!(waiting.signal(failed()), Some(Signal::Closed));
    }

    #[test]
    fn several_subtitle_files_are_reported_once() {
        let waiting = Waiting::default();
        let reply = |ok| Event::Reply { id: SUBTITLES, ok };
        waiting.subtitles.set(3);
        assert_eq!([waiting.signal(reply(true)), waiting.signal(reply(false))], [None, None]);
        assert_eq!(waiting.signal(reply(true)), Some(Signal::Subtitles(false)));
        waiting.subtitles.set(1);
        assert_eq!(waiting.signal(reply(true)), Some(Signal::Subtitles(true)));
    }

    /// Needs libmpv next to the test binary and a video of 10 seconds or more.
    /// Run with: TP_PLAYER_FILE=path/to/video.mp4 cargo test player -- --ignored
    #[test]
    #[ignore = "needs libmpv and a real video"]
    fn tells_what_becomes_of_real_files() {
        use std::time::{Duration, Instant};
        let Ok(file) = std::env::var("TP_PLAYER_FILE") else { return };
        let dir = crate::test_dir::TestDir::new("player");
        let at = |name: &str, bytes: &[u8]| {
            std::fs::write(dir.join(name), bytes).unwrap();
            dir.join(name).to_string_lossy().into_owned()
        };
        let broken = at("broken.mp4", b"not a video at all");
        let (good, bad) = (at("good.srt", b"1\n00:00:01,000 --> 00:00:03,000\nhello\n"), at("bad.srt", b"\0\x01"));
        let mut player = Player::new().expect("libmpv");
        player.mpv.set_property_string("ao", "null");

        fn wait(player: &mut Player, what: &str, mut done: impl FnMut(&State, &[Signal]) -> bool) -> Vec<Signal> {
            let (start, mut seen) = (Instant::now(), Vec::new());
            loop {
                seen.extend(player.pump());
                if done(&player.state, &seen) {
                    return seen;
                }
                assert!(start.elapsed() < Duration::from_secs(10), "{what}: {seen:?} {:?}", player.state);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let failed = |seen: &[Signal]| seen.iter().any(|s| matches!(s, Signal::Failed(_)));
        let loaded = |seen: &[Signal]| seen.contains(&Signal::Loaded);

        player.open(&broken);
        wait(&mut player, "a broken file", |_, seen| failed(seen));
        // Another one is asked for before the first gave up: only that counts.
        player.open(&broken);
        player.open(&file);
        let seen = wait(&mut player, "a good file", |s, seen| loaded(seen) && s.duration > 0.0);
        assert!(!failed(&seen), "{seen:?}");

        player.load_subtitles(std::slice::from_ref(&good));
        wait(&mut player, "subtitles", |_, seen| seen.contains(&Signal::Subtitles(true)));
        assert!(player.tracks("sub").iter().any(|t| t.selected));
        player.load_subtitles(&[good, bad]);
        wait(&mut player, "one bad subtitle file", |_, seen| seen.contains(&Signal::Subtitles(false)));

        player.set_speed(1.5);
        player.set_volume(40.0);
        player.toggle_pause();
        wait(&mut player, "settings", |s, _| s.paused && s.speed == 1.5 && s.volume == 40.0);
        player.play();
        player.seek_to(player.state.duration - 0.3, true);
        wait(&mut player, "the end", |s, _| s.eof);
        player.play();
        wait(&mut player, "playing again", |s, _| !s.eof && !s.paused && s.position > 0.2 && s.position < 3.0);
        player.stop();
        wait(&mut player, "stopping", |s, seen| s.idle && seen.contains(&Signal::Closed));
    }

    #[test]
    fn flips_become_filters() {
        assert_eq!(flip_filters(false, false), "");
        assert_eq!(flip_filters(true, false), "hflip");
        assert_eq!(flip_filters(false, true), "vflip");
        assert_eq!(flip_filters(true, true), "hflip,vflip");
    }

    #[test]
    fn flipping_needs_frames_the_filters_can_reach() {
        assert_eq!(hwdec_mode(true, false), "auto-safe");
        assert_eq!(hwdec_mode(true, true), "auto-copy-safe");
        assert_eq!(hwdec_mode(false, true), "no");
        assert_eq!(hwdec_mode(false, false), "no");
    }

    #[test]
    fn presets_step_and_stop_at_the_ends() {
        assert_eq!(next_speed(1.0, 1), 1.25);
        assert_eq!(next_speed(1.0, -1), 0.75);
        assert_eq!(next_speed(4.0, 1), 4.0);
        assert_eq!(next_speed(0.25, -1), 0.25);
    }

    #[test]
    fn presets_step_from_a_fine_speed_to_the_neighbor() {
        assert_eq!(next_speed(1.1, 1), 1.25);
        assert_eq!(next_speed(1.1, -1), 1.0);
    }

    #[test]
    fn fine_steps_stay_clean_and_in_range() {
        assert!((fine_speed(1.0, 1) - 1.05).abs() < 1e-9);
        assert!((fine_speed(1.05, -1) - 1.0).abs() < 1e-9);
        assert_eq!(fine_speed(4.0, 1), 4.0);
        assert_eq!(fine_speed(0.25, -1), 0.25);
    }
}
