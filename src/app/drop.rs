//! Files dragged in from outside. While a video plays, the window splits in
//! two: the top half plays them now (as before), the bottom half queues them
//! to play after the current video. Subtitle files are loaded onto the video
//! that's playing instead.

use super::*;

/// Where dropped videos go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Zone {
    Now,
    Later,
}

/// What's being dragged in: (videos and folders, subtitle files).
fn split(paths: Vec<String>) -> (Vec<String>, Vec<String>) {
    paths.into_iter().partition(|p| !playlist::is_subtitle(std::path::Path::new(p)))
}

/// The half the pointer is over. egui doesn't hear the mouse during a drag
/// from outside, so it's read from the system; unknown counts as the top.
fn zone(ctx: &egui::Context, area: Rect) -> Zone {
    let at = float_window::pointer_in_window(ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()));
    match at {
        Some(p) if p.y > area.center().y => Zone::Later,
        _ => Zone::Now,
    }
}

impl App {
    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| !p.state.idle)
    }

    /// The current video stopped on its last frame, and that was dealt with:
    /// an end seen only this frame still moves on by itself.
    fn ended(&self) -> bool {
        let current = self.playlist.current.and_then(|i| self.playlist.items.get(i));
        self.was_eof
            && self.player.as_ref().is_some_and(|p| p.state.eof && current.is_some_and(|item| item.path == p.state.path))
    }

    /// Files dropped on the window.
    pub(super) fn on_drop(&mut self, ctx: &egui::Context, dropped: Vec<String>) {
        if self.multi.on {
            // Handled in flush_open, where `self` isn't borrowed.
            self.multi_drop.extend(dropped);
            return;
        }
        let (videos, subtitles) = split(dropped);
        if videos.is_empty() {
            self.load_subtitles(ctx, &subtitles);
            return;
        }
        if self.playing() && zone(ctx, ctx.content_rect()) == Zone::Later {
            let n = self.playlist.insert_after_current(&videos);
            self.side.scroll_to_current = true;
            if n == 0 {
                self.show_osd(ctx, tr("This video is already playing"));
            } else if self.ended() {
                // Its end has been and gone, so nothing else would start them.
                self.on_eof();
            } else {
                self.show_osd(ctx, tf("{} added · plays after this video", &[&n]));
            }
        } else {
            self.pending_open.extend(videos);
        }
    }

    fn load_subtitles(&mut self, ctx: &egui::Context, files: &[String]) {
        let Some(player) = self.player.as_ref().filter(|p| !p.state.idle) else {
            self.show_osd(ctx, tr("Open a video before adding subtitles"));
            return;
        };
        for f in files {
            player.mpv.command_async(&["sub-add", f, "select"]);
        }
        self.show_osd(ctx, "SUBTITLE  LOADED");
    }

    /// Shows where files being dragged in will go.
    pub(super) fn draw_drop_overlay(&self, ctx: &egui::Context, painter: &egui::Painter, full: Rect) {
        let hovered: Vec<String> = ctx.input(|i| {
            i.raw.hovered_files.iter().filter_map(|f| f.path.as_ref()).map(|p| p.to_string_lossy().into_owned()).collect()
        });
        let any = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !any || self.multi.on {
            return;
        }
        // Keep reading the pointer: egui gets no events during the drag.
        ctx.request_repaint_after_secs(0.05);
        painter.rect_filled(full, 0.0, theme::scrim(150));
        let (videos, subtitles) = split(hovered);
        let only_subtitles = videos.is_empty() && !subtitles.is_empty();
        let panel = |r: Rect, on: bool, icon: Option<Icon>, title: &str, note: &str| {
            let inner = r.shrink(12.0);
            if on {
                painter.rect_filled(inner, 14.0, theme::accent_alpha(28));
            }
            let stroke = Stroke::new(1.5, if on { ACCENT } else { TEXT_3 });
            icons::corner_brackets(painter, inner, 24.0, stroke);
            let c = inner.center();
            let color = if on { TEXT } else { TEXT_2 };
            if let Some(icon) = icon {
                icons::draw(painter, icon, c - vec2(0.0, 30.0), 22.0, color);
            }
            painter.text(c, Align2::CENTER_CENTER, title, FontId::proportional(17.0), color);
            painter.text(c + vec2(0.0, 24.0), Align2::CENTER_CENTER, note, FontId::proportional(12.0), TEXT_3);
        };
        if only_subtitles {
            let note = if self.playing() { tr("Adds it to the video that's playing") } else { tr("Open a video before adding subtitles") };
            panel(full, self.playing(), None, tr("Drop to load subtitles"), note);
            return;
        }
        if !self.playing() {
            panel(full, true, Some(Icon::Play), tr("Drop to play"), "");
            return;
        }
        let later = zone(ctx, full) == Zone::Later;
        let mid = full.center().y;
        let top = Rect::from_min_max(full.min, pos2(full.right(), mid));
        let bottom = Rect::from_min_max(pos2(full.left(), mid), full.max);
        panel(top, !later, Some(Icon::Play), tr("Play now"), tr("Replaces the playlist"));
        panel(bottom, later, Some(Icon::Next), tr("Play later"), tr("Plays after this video, in the playlist"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitles_are_told_apart_from_videos() {
        let (videos, subs) = split(vec!["/a/b.mkv".into(), "/a/b.SRT".into(), "/a/c.ass".into(), "/a/folder".into()]);
        assert_eq!(videos, ["/a/b.mkv", "/a/folder"]);
        assert_eq!(subs, ["/a/b.SRT", "/a/c.ass"]);
    }
}
