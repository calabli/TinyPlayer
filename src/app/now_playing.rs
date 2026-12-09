//! What belongs to the file that's playing. Opening another file replaces it
//! whole, so nothing from the last one is left behind.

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
}

/// Where a file starts, ahead of the resume setting.
pub(super) enum StartFrom {
    /// Taken over from a multi-view slot: it carries on from this position
    /// and pause state.
    TakeOver { position: f64, paused: bool },
    /// Opened from the favorites: the moment it was favorited at.
    Favorite(f64),
}
