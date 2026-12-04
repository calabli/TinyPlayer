//! Reads duration/resolution and grabs a thumbnail for a media file using a
//! headless libmpv instance (`vo=image`). Runs on a background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::mpv::{Event, Format, Mpv, PropValue};

/// Thumbnails are scaled to this width (height keeps the aspect ratio).
const THUMB_WIDTH: u32 = 480;
const PER_FILE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Default, Clone)]
pub struct Info {
    pub duration: f64,
    pub width: i64,
    pub height: i64,
    /// Where the thumbnail was written, if the file has video.
    pub thumb: Option<PathBuf>,
    /// The file opened but no frame came in time: the next scan tries the
    /// thumbnail again.
    pub timed_out: bool,
}

pub struct Prober {
    mpv: Option<Mpv>,
    /// Scratch directory mpv writes frames into; emptied per file.
    out_dir: PathBuf,
}

/// Reads duration without drawing, decoding a thumbnail or opening audio output.
/// One instance can be reused for a batch of local playlist entries.
pub struct DurationProbe {
    mpv: Option<Mpv>,
}

impl DurationProbe {
    pub fn new() -> Result<Self, String> {
        let mpv = Mpv::new(&[
            ("vo", "null"), ("ao", "null"), ("pause", "yes"), ("idle", "yes"),
            ("hwdec", "no"), ("sid", "no"), ("terminal", "no"), ("config", "no"),
            ("load-scripts", "no"), ("ytdl", "no"), ("input-default-bindings", "no"),
        ])?;
        Ok(Self { mpv: Some(mpv) })
    }

    pub fn duration(&mut self, path: &str, cancel: &AtomicBool) -> Option<f64> {
        let mpv = self.mpv.as_ref()?;
        mpv.command(&["loadfile", path, "replace"]).ok()?;
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut loaded = false;
        while !cancel.load(Ordering::Relaxed) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match mpv.wait_event(left.as_secs_f64().min(0.1)) {
                Some(Event::FileLoaded) => loaded = true,
                Some(Event::EndFile | Event::Shutdown) => return None,
                _ => {}
            }
            if loaded
                && let Some(secs) = mpv.get_string("duration").and_then(|s| s.parse::<f64>().ok())
                    .filter(|s| s.is_finite() && *s > 0.0) {
                    let _ = mpv.command(&["stop"]);
                    if !wait_end(mpv, Duration::from_millis(250)) {
                        self.mpv = Self::new().ok().and_then(|fresh| fresh.mpv);
                    }
                    return Some(secs);
                }
        }
        if !cancel.load(Ordering::Relaxed) {
            // Drop the timed-out handle so a late event can't describe the next file.
            self.mpv = Self::new().ok().and_then(|fresh| fresh.mpv);
        }
        None
    }
}

impl Prober {
    pub fn new(work_dir: &Path) -> Result<Self, String> {
        let out_dir = work_dir.join("probe-tmp");
        std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        let mpv = Self::make_mpv(&out_dir)?;
        Ok(Self { mpv: Some(mpv), out_dir })
    }

    fn make_mpv(out_dir: &Path) -> Result<Mpv, String> {
        let out = out_dir.to_string_lossy().into_owned();
        let scale = format!("scale=w={THUMB_WIDTH}:h=-2");
        let mpv = Mpv::new(&[
            ("vo", "image"),
            ("vo-image-format", "jpg"),
            ("vo-image-jpeg-quality", "82"),
            ("vo-image-outdir", &out),
            ("vf", &scale),
            ("ao", "null"),
            ("aid", "no"),
            ("sid", "no"),
            ("hwdec", "no"),
            ("frames", "1"),
            ("start", "10%"),
            ("idle", "yes"),
            ("keep-open", "no"),
            ("terminal", "no"),
            ("config", "no"),
            ("osc", "no"),
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("input-default-bindings", "no"),
        ])?;
        for (name, fmt) in [("duration", Format::Double), ("width", Format::Int), ("height", Format::Int)] {
            mpv.observe(name, fmt);
        }
        Ok(mpv)
    }

    /// Probes `path` and moves its thumbnail to `thumb_dest` (if any frame
    /// was produced). Returns None if the file couldn't be opened in time.
    pub fn probe(&mut self, path: &Path, thumb_dest: &Path) -> Option<Info> {
        if self.mpv.is_none() {
            self.mpv = Self::make_mpv(&self.out_dir).ok();
        }
        let mpv = self.mpv.as_ref()?;
        clear_dir(&self.out_dir);
        let p = path.to_string_lossy();
        mpv.command(&["loadfile", &p, "replace"]).ok()?;

        let mut info = Info::default();
        let mut loaded = false;
        let mut reset_mpv = false;
        let deadline = Instant::now() + PER_FILE_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // Drain the stop's EndFile so it can't end the next probe early.
                let _ = mpv.command(&["stop"]);
                if !wait_end(mpv, Duration::from_secs(1)) {
                    reset_mpv = true;
                }
                // A file that opened keeps the duration and size already read,
                // even with no thumbnail in time.
                info.timed_out = true;
                break;
            }
            match mpv.wait_event(left.as_secs_f64()) {
                Some(Event::FileLoaded) => loaded = true,
                Some(Event::EndFile) => break,
                Some(Event::Shutdown) => {
                    reset_mpv = true;
                    loaded = false;
                    break;
                }
                Some(Event::PropertyChange { name, value }) => match (name.as_str(), value) {
                    ("duration", PropValue::Double(d)) => info.duration = d,
                    ("width", PropValue::Int(w)) => info.width = w,
                    ("height", PropValue::Int(h)) => info.height = h,
                    _ => {}
                },
                _ => {}
            }
        }
        if reset_mpv {
            self.mpv = None;
        }
        if !loaded {
            return None;
        }

        if let Some(frame) = first_jpg(&self.out_dir) {
            if let Some(parent) = thumb_dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::rename(&frame, thumb_dest).is_ok() || std::fs::copy(&frame, thumb_dest).is_ok() {
                info.thumb = Some(thumb_dest.to_path_buf());
            }
        }
        Some(info)
    }
}

fn wait_end(mpv: &Mpv, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        match mpv.wait_event(left.as_secs_f64()) {
            Some(Event::EndFile) => return true,
            Some(Event::Shutdown) | None => return false,
            _ => {}
        }
    }
}

pub fn clear_dir(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn first_jpg(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs libmpv next to the test binary and a real video.
    /// Run with: TP_PROBE_FILE=path/to/video.mp4 cargo test probe -- --ignored
    #[test]
    #[ignore]
    fn probes_a_real_file() {
        let Some(file) = std::env::var_os("TP_PROBE_FILE") else { return };
        let dir = std::env::temp_dir().join("tinyplayer-probe-test");
        let mut prober = Prober::new(&dir).expect("libmpv");
        let dest = dir.join("thumb.jpg");
        let _ = std::fs::remove_file(&dest);
        let t = Instant::now();
        let info = prober.probe(Path::new(&file), &dest).expect("probe");
        eprintln!("{info:?} in {:?}", t.elapsed());
        assert!(info.duration > 0.0);
        assert!(info.width > 0 && info.height > 0);
        assert!(dest.exists(), "thumbnail written");
    }

    #[test]
    #[ignore]
    fn reads_consecutive_playlist_durations() {
        let Some(file) = std::env::var_os("TP_PROBE_FILE") else { return };
        let cancel = AtomicBool::new(false);
        let mut probe = DurationProbe::new().expect("libmpv");
        let first = probe.duration(&file.to_string_lossy(), &cancel).expect("first duration");
        assert!(first > 0.0);
        if let Some(other) = std::env::var_os("TP_DURATION_OTHER") {
            let second = probe.duration(&other.to_string_lossy(), &cancel).expect("second duration");
            assert!(second > 0.0 && (second - first).abs() > 1.0);
        }
        assert_eq!(probe.duration(&file.to_string_lossy(), &cancel), Some(first));
    }

}
