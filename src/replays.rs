//! The parts of a file its viewer keeps coming back to, from what was really
//! played: how many times each small stretch ran, and where that stands out
//! from what's around it.

use crate::history::Store;

/// A file is counted in this many equal stretches: 6 seconds each in a
/// two-hour film.
pub const BINS: usize = 1200;
/// Counts are saved in hundredths of a pass, as a stretch can be played partly.
const UNIT: f32 = 100.0;
/// How far around a stretch, on each side, its surroundings reach. A part
/// longer than this isn't a highlight but half the file.
const AROUND: usize = BINS / 4;
/// Passes beyond the surroundings from which a stretch belongs to a hill.
const HILL_FROM: f32 = 0.25;
/// A hill counts once its top was played for about the third time: twice is
/// often just going back for something missed.
const PEAK_FROM: f32 = 1.5;
/// Going back for a line of dialogue a few times doesn't count either: a hill
/// needs this many seconds of repeats, or this share of a short file.
const REPEATED_SECS: f64 = 15.0;
const REPEATED_SHARE: f64 = 0.05;
/// Hills reach full height at this many repeats, or at the file's highest.
const FULL_HEIGHT_FROM: f32 = 4.0;
/// Widens and rounds a hill, so a short part in a long film can be seen.
const SMOOTH: usize = 4;
/// Tops closer than this are one part.
const JOIN: usize = BINS / 100;
/// Jumping to a part lands this much before it.
const LEAD_SECS: f64 = 2.0;
/// Going back this soon after a part starts means the one before it.
const RESTART_SECS: f64 = 3.0;
/// A part this close ahead is the one we're already arriving at.
const NEXT_MARGIN_SECS: f64 = 1.0;

/// How often each stretch of one file was played.
#[derive(Default)]
pub struct Replays {
    /// As in the database, in hundredths; empty if nothing is.
    saved: Vec<u16>,
    /// Passes since then; empty if none.
    pending: Vec<f32>,
}

impl Replays {
    pub fn load(store: &Store, key: &str) -> Self {
        Self { saved: store.replays(key), pending: Vec::new() }
    }

    /// Counts playing from `from` to `to`, in seconds.
    pub fn add(&mut self, from: f64, to: f64, duration: f64) {
        if duration <= 0.0 || to <= from {
            return;
        }
        let bin = |t: f64| (t / duration).clamp(0.0, 1.0) * BINS as f64;
        let (from, to) = (bin(from), bin(to));
        self.pending.resize(BINS, 0.0);
        for i in from as usize..(to.ceil() as usize).min(BINS) {
            let part = to.min((i + 1) as f64) - from.max(i as f64);
            self.pending[i] += part.max(0.0) as f32;
        }
    }

    /// Adds what's new to the database. If that is busy, it stays for the
    /// next call. Returns whether anything was written.
    pub fn save(&mut self, store: &Store, key: &str) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        let Some(saved) = store.add_replays(key, &self.pending) else { return false };
        self.saved = saved;
        self.pending.clear();
        true
    }

    /// The parts that stand out, for a file this long.
    pub fn parts(&self, duration: f64) -> Parts {
        let mut passes = self.saved.clone();
        passes.resize(BINS, 0);
        add_passes(&mut passes, &self.pending);
        find(&passes, duration)
    }
}

/// Adds played passes to saved counts.
pub fn add_passes(saved: &mut [u16], added: &[f32]) {
    for (count, passes) in saved.iter_mut().zip(added) {
        *count = count.saturating_add((passes * UNIT).round() as u16);
    }
}

pub fn encode(counts: &[u16]) -> Vec<u8> {
    counts.iter().flat_map(|c| c.to_le_bytes()).collect()
}

/// Empty if it isn't one count per stretch.
pub fn decode(blob: &[u8]) -> Vec<u16> {
    if blob.len() != BINS * 2 {
        return Vec::new();
    }
    blob.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect()
}

/// One part watched again and again, as fractions of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub start: f64,
    pub end: f64,
}

impl Part {
    /// Where jumping to it lands.
    pub fn landing(&self, duration: f64) -> f64 {
        (self.start * duration - LEAD_SECS).max(0.0)
    }
}

/// What the seek bar shows of it.
#[derive(Clone, Debug, Default)]
pub struct Parts {
    /// The hills' height per stretch, 0 to 1. Empty if there are none.
    pub heights: Vec<f32>,
    /// In time order.
    pub list: Vec<Part>,
}

impl Parts {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn contains(&self, fraction: f64) -> bool {
        self.list.iter().any(|p| (p.start..p.end).contains(&fraction))
    }

    pub fn next(&self, pos: f64, duration: f64) -> Option<usize> {
        self.list.iter().position(|p| p.landing(duration) > pos + NEXT_MARGIN_SECS)
    }

    pub fn prev(&self, pos: f64, duration: f64) -> Option<usize> {
        self.list.iter().rposition(|p| p.landing(duration) < pos - RESTART_SECS)
    }
}

/// For each stretch, the passes beyond the first and beyond what is usual
/// around it.
///
/// "Usual" is the median of an equally long run on both sides, shorter toward
/// the ends of the file. Such a median follows a step or a slope exactly, so
/// watching everything twice, being halfway through the second time, or often
/// starting over without finishing leaves nothing over. Only a hill does.
fn beyond_usual(passes: &[u16]) -> Vec<f32> {
    let mut window: Vec<u16> = Vec::with_capacity(2 * AROUND + 1);
    let (mut lo, mut hi) = (0, 0);
    (0..passes.len())
        .map(|i| {
            let reach = AROUND.min(i).min(passes.len() - 1 - i);
            while hi <= i + reach {
                let at = window.partition_point(|v| *v < passes[hi]);
                window.insert(at, passes[hi]);
                hi += 1;
            }
            while lo < i - reach {
                window.remove(window.partition_point(|v| *v < passes[lo]));
                lo += 1;
            }
            let usual = f32::from(window[window.len() / 2]).max(UNIT);
            (f32::from(passes[i]) - usual).max(0.0) / UNIT
        })
        .collect()
}

fn find(passes: &[u16], duration: f64) -> Parts {
    let mut extra = beyond_usual(passes);
    let n = extra.len();
    let bin_secs = duration / n as f64;
    let needed = REPEATED_SECS.min(duration * REPEATED_SHARE);
    let mut list: Vec<Part> = Vec::new();
    let mut i = 0;
    while i < n {
        if extra[i] < HILL_FROM {
            extra[i] = 0.0;
            i += 1;
            continue;
        }
        let end = (i..n).find(|&k| extra[k] < HILL_FROM).unwrap_or(n);
        let hill = &mut extra[i..end];
        let peak = hill.iter().copied().fold(0.0, f32::max);
        let repeated = f64::from(hill.iter().sum::<f32>()) * bin_secs;
        if peak < PEAK_FROM || repeated < needed {
            hill.fill(0.0);
        } else {
            // The part itself is the upper half: its foot is wide when it was
            // sometimes started a little earlier.
            let mut last_top = None;
            for (k, _) in hill.iter().enumerate().filter(|(_, v)| **v >= peak / 2.0) {
                let stop = (i + k + 1) as f64 / n as f64;
                match (last_top, list.last_mut()) {
                    (Some(t), Some(part)) if k - t <= JOIN => part.end = stop,
                    _ => list.push(Part { start: (i + k) as f64 / n as f64, end: stop }),
                }
                last_top = Some(k);
            }
        }
        i = end;
    }
    if list.is_empty() {
        return Parts::default();
    }
    let full = extra.iter().copied().fold(FULL_HEIGHT_FROM, f32::max);
    let heights: Vec<f32> = extra.iter().map(|e| e.ln_1p() / full.ln_1p()).collect();
    Parts { heights: smooth(&heights), list }
}

/// Widens every top, then averages: tops keep their height, edges slope.
fn smooth(v: &[f32]) -> Vec<f32> {
    let around = |v: &[f32], i: usize| i.saturating_sub(SMOOTH)..(i + SMOOTH + 1).min(v.len());
    let wide: Vec<f32> = (0..v.len()).map(|i| v[around(v, i)].iter().copied().fold(0.0, f32::max)).collect();
    (0..v.len())
        .map(|i| {
            let r = around(&wide, i);
            let len = r.len() as f32;
            wide[r].iter().sum::<f32>() / len
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: f64 = 7200.0;

    /// The parts after playing these stretches, in seconds.
    fn after(duration: f64, played: &[(f64, f64)]) -> Parts {
        let mut r = Replays::default();
        for (from, to) in played {
            r.add(*from, *to, duration);
        }
        r.parts(duration)
    }

    fn close(a: f64, b: f64, within: f64) -> bool {
        (a - b).abs() <= within
    }

    #[test]
    fn a_part_watched_three_times_stands_out() {
        let twice = after(FILM, &[(0.0, FILM), (3000.0, 3060.0)]);
        assert!(twice.is_empty(), "going back once isn't a habit");

        let p = after(FILM, &[(0.0, FILM), (3000.0, 3060.0), (3000.0, 3060.0)]);
        assert_eq!(p.list.len(), 1);
        assert!(close(p.list[0].start * FILM, 3000.0, 6.0), "{:?}", p.list);
        assert!(close(p.list[0].end * FILM, 3060.0, 6.0), "{:?}", p.list);
        assert!(p.contains(3030.0 / FILM) && !p.contains(3100.0 / FILM));
        assert_eq!(p.heights.len(), BINS);
        assert_eq!(p.heights[0], 0.0);
    }

    #[test]
    fn it_works_without_ever_watching_the_whole_file() {
        let p = after(FILM, &[(3000.0, 3060.0); 3]);
        assert_eq!(p.list.len(), 1);
    }

    #[test]
    fn watching_everything_again_marks_nothing() {
        let whole = (0.0, FILM);
        assert!(after(FILM, &[whole]).is_empty());
        assert!(after(FILM, &[whole; 5]).is_empty());
        // Partway through another time, wherever that is.
        for to in [0.03, 0.19, 0.33, 0.5, 0.66, 0.97] {
            let mut played = vec![whole; 2];
            played.extend([(0.0, FILM * to); 3]);
            assert!(after(FILM, &played).is_empty(), "up to {to}");
        }
    }

    #[test]
    fn starting_over_without_finishing_marks_nothing() {
        let tries: Vec<(f64, f64)> = (1..12).map(|i| (0.0, f64::from(i) * 300.0)).collect();
        assert!(after(FILM, &tries).is_empty());
    }

    #[test]
    fn a_line_heard_again_marks_nothing() {
        assert!(after(FILM, &[(0.0, FILM), (600.0, 605.0), (600.0, 605.0)]).is_empty());
        // In a short clip less is enough.
        let clip = after(60.0, &[(0.0, 60.0), (30.0, 34.0), (30.0, 34.0)]);
        assert_eq!(clip.list.len(), 1);
    }

    #[test]
    fn a_favorite_part_stands_out_of_a_second_viewing() {
        let mut played = vec![(0.0, FILM), (0.0, 4000.0)];
        played.extend([(3000.0, 3060.0); 2]);
        assert_eq!(after(FILM, &played).list.len(), 1);
    }

    #[test]
    fn a_part_starts_at_its_top_not_at_an_early_start() {
        let mut played = vec![(0.0, FILM), (2800.0, 3060.0)];
        played.extend([(3000.0, 3060.0); 5]);
        let p = after(FILM, &played);
        assert_eq!(p.list.len(), 1);
        assert!(close(p.list[0].start * FILM, 3000.0, 6.0), "{:?}", p.list);
    }

    #[test]
    fn a_looped_part_does_not_hide_the_others() {
        let mut played = vec![(1000.0, 1010.0); 400];
        played.extend([(5000.0, 5060.0); 3]);
        let p = after(FILM, &played);
        assert_eq!(p.list.len(), 2);
        let height = |t: f64| p.heights[(t / FILM * BINS as f64) as usize];
        assert!(height(1005.0) > 0.9);
        assert!(height(5030.0) > 0.15);
        assert!(p.heights.iter().all(|h| (0.0..=1.0).contains(h)));
    }

    #[test]
    fn jumps_go_from_part_to_part() {
        let mut played = vec![(1000.0, 1060.0); 3];
        played.extend([(5000.0, 5060.0); 3]);
        let p = after(FILM, &played);
        assert_eq!(p.next(0.0, FILM), Some(0));
        let first = p.list[0].landing(FILM);
        assert!(close(first, 998.0, 6.0));
        // Having just landed there, the next one is the other.
        assert_eq!(p.next(first, FILM), Some(1));
        assert_eq!(p.prev(first, FILM), None);
        assert_eq!(p.prev(first + 20.0, FILM), Some(0), "back to its start");
        let second = p.list[1].landing(FILM);
        assert_eq!(p.prev(second, FILM), Some(0));
        assert_eq!(p.next(second, FILM), None);
    }

    #[test]
    fn steps_of_any_length_add_up_to_what_was_played() {
        let mut r = Replays::default();
        let mut t = 100.0;
        while t < 200.0 {
            r.add(t, t + 0.04, FILM);
            t += 0.04;
        }
        let secs = f64::from(r.pending.iter().sum::<f32>()) * FILM / BINS as f64;
        assert!(close(secs, 100.0, 0.2), "{secs}");
        r.add(50.0, 40.0, FILM);
        r.add(FILM - 1.0, FILM + 5.0, FILM);
        r.add(0.0, 1.0, 0.0);
        let secs = f64::from(r.pending.iter().sum::<f32>()) * FILM / BINS as f64;
        assert!(close(secs, 101.0, 0.2), "{secs}");
    }

    #[test]
    fn counts_survive_being_saved() {
        let mut counts = vec![0; BINS];
        add_passes(&mut counts, &vec![1.5; BINS]);
        add_passes(&mut counts, &[1e9]);
        assert_eq!((counts[0], counts[1]), (u16::MAX, 150));
        assert_eq!(decode(&encode(&counts)), counts);
        assert!(decode(&[1, 2, 3]).is_empty());
    }
}
