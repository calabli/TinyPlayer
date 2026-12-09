//! What belongs to the file that's playing. Opening another file replaces it
//! whole, so nothing from the last one is left behind.

use std::time::{Duration, Instant};

use crate::ab_loop::AbLoop;
use crate::marks::Marks;
use crate::view::View;

#[derive(Default)]
pub(super) struct NowPlaying {
    /// Whether it's favorited; None if it isn't in the library.
    pub fav: Option<bool>,
    /// Its size, for the top bar; None for a stream.
    pub size: Option<u64>,
    pub ab: AbLoop,
    pub view: View,
    pub marks: Marks,
    /// (saved position, time shown) while asking whether to resume.
    pub resume_prompt: Option<(f64, f64)>,
    /// (frames rendered, time) when it opened, until it has shown a frame of
    /// its own. Until then mpv's core waits on the render thread, which is
    /// this one, so nothing here may make a call into mpv that waits for the core.
    pub opening_at_frame: Option<(u64, Instant)>,
}

/// Where a file starts, ahead of the resume setting.
pub(super) enum StartFrom {
    /// Taken over from a multi-view slot: it carries on from this position
    /// and pause state.
    TakeOver { position: f64, paused: bool },
    /// Opened from the favorites: the moment it was favorited at.
    Favorite(f64),
}

/// A start waiting for its file to load. It lapses after a while, so one
/// whose file never opened can't catch a later open of the same file.
pub(super) struct NextStart {
    path: String,
    from: StartFrom,
    set: Instant,
}

const NEXT_START_FOR: Duration = Duration::from_secs(60);
/// A file with no video shows no frame: it counts as open after this long.
pub(super) const OPENING_AT_MOST: Duration = Duration::from_secs(1);

impl NextStart {
    /// Only the latest one is kept: a later start replaces an earlier one.
    pub fn new(path: String, from: StartFrom) -> Self {
        Self { path, from, set: Instant::now() }
    }

    /// The start for `path` if it's still waiting; any other is dropped.
    pub fn take_for(slot: &mut Option<Self>, path: &str) -> Option<StartFrom> {
        slot.take().filter(|s| s.path == path && s.set.elapsed() < NEXT_START_FOR).map(|s| s.from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_start_matches_path_and_lapses() {
        let mut slot = Some(NextStart::new("a".into(), StartFrom::Favorite(5.0)));
        assert!(NextStart::take_for(&mut slot, "b").is_none());
        assert!(slot.is_none(), "another file's load drops it");
        let mut slot = Some(NextStart::new("a".into(), StartFrom::Favorite(5.0)));
        assert!(matches!(NextStart::take_for(&mut slot, "a"), Some(StartFrom::Favorite(at)) if at == 5.0));
        let mut stale = NextStart::new("a".into(), StartFrom::Favorite(5.0));
        stale.set -= NEXT_START_FOR + Duration::from_secs(1);
        assert!(NextStart::take_for(&mut Some(stale), "a").is_none());
    }
}
