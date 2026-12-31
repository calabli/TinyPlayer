//! Thumbnails: decoding on a background thread and keeping a bounded cache.

use super::*;

/// Thumbnail textures, and the loader that decodes them.
#[derive(Default)]
pub(crate) struct Thumbs {
    /// id -> (thumbnail path, texture, frame it was last drawn)
    pub(super) cache: HashMap<i64, (String, TextureHandle, u64)>,
    pub(super) frame: u64,
    pub(super) failed: HashSet<i64>,
    pub(super) loader: Option<ThumbLoader>,
}

/// Reads and decodes a thumbnail file.
pub(super) fn decode_thumb(path: &str) -> Option<egui::ColorImage> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

pub(super) type ThumbResult = (i64, String, Option<egui::ColorImage>);

/// Reads and decodes thumbnails on a thread of its own, so a slow disk or a
/// fast scroll doesn't hold up the interface.
pub(super) struct ThumbLoader {
    pub(super) jobs: mpsc::Sender<(i64, String)>,
    pub(super) results: mpsc::Receiver<ThumbResult>,
    /// Asked for and not back yet.
    pub(super) waiting: HashSet<i64>,
}

impl Thumbs {
    /// Texture for `id` if loaded, marking it as used this frame.
    pub(crate) fn use_thumb(&mut self, id: i64) -> Option<egui::TextureId> {
        let frame = self.frame;
        self.cache.get_mut(&id).map(|(_, t, used)| {
            *used = frame;
            t.id()
        })
    }

    /// Drops the least recently drawn textures beyond [`MAX_THUMBS`].
    /// Never drops one drawn this frame.
    pub(crate) fn evict_thumbs(&mut self) {
        self.frame += 1;
        if self.cache.len() <= MAX_THUMBS {
            return;
        }
        let mut by_age: Vec<(u64, i64)> = self.cache.iter().map(|(id, (_, _, used))| (*used, *id)).collect();
        by_age.sort_unstable();
        let excess = self.cache.len() - MAX_THUMBS;
        let current = self.frame - 1;
        for (used, id) in by_age.into_iter().take(excess) {
            if used >= current {
                break;
            }
            self.cache.remove(&id);
        }
    }

    pub(crate) fn request(&mut self, ctx: &egui::Context, id: i64, path: &str) {
        if !self.cache.contains_key(&id) && !self.failed.contains(&id) {
            self.loader.get_or_insert_with(|| ThumbLoader::start(ctx.clone())).request(id, path.to_owned());
        }
    }

    pub(crate) fn retain(&mut self, ids: &HashSet<i64>) {
        self.cache.retain(|id, _| ids.contains(id));
        self.failed.retain(|id| ids.contains(id));
    }

    pub(crate) fn receive(&mut self, ctx: &egui::Context, current: impl Fn(i64, &str) -> bool) {
        let Some(loader) = &mut self.loader else { return };
        for (id, path, image) in loader.take() {
            if !current(id, &path) {
                continue;
            }
            match image {
                Some(image) => {
                    let texture = ctx.load_texture(format!("thumb-{id}"), image, egui::TextureOptions::LINEAR);
                    self.cache.insert(id, (path, texture, self.frame));
                }
                None => { self.failed.insert(id); }
            }
        }
    }
}

impl LibraryView {
    pub(super) fn use_thumb(&mut self, id: i64) -> Option<egui::TextureId> {
        self.thumbs.use_thumb(id)
    }

    pub(super) fn evict_thumbs(&mut self) {
        self.thumbs.evict_thumbs();
    }

    pub(super) fn ensure_thumb(&mut self, ctx: &egui::Context, id: i64) {
        if let Some(path) = find_video(&self.index, &self.videos, &self.hidden, id).and_then(|v| v.thumb.as_deref()) {
            self.thumbs.request(ctx, id, path);
        }
    }

    pub(super) fn receive_thumbs(&mut self, ctx: &egui::Context) {
        self.thumbs.receive(ctx, |id, path| {
            find_video(&self.index, &self.videos, &self.hidden, id).and_then(|v| v.thumb.as_deref()) == Some(path)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_scroll_evicts_old_textures_and_keeps_the_visible_ones() {
        let ctx = egui::Context::default();
        let mut thumbs = Thumbs::default();
        for id in 0..(MAX_THUMBS as i64 + 10) {
            let image = egui::ColorImage::filled([1, 1], egui::Color32::BLACK);
            let texture = ctx.load_texture(format!("test-{id}"), image, Default::default());
            thumbs.cache.insert(id, (String::new(), texture, thumbs.frame));
            thumbs.evict_thumbs();
        }
        assert_eq!(thumbs.cache.len(), MAX_THUMBS);
        assert!(thumbs.use_thumb(0).is_none());
        assert!(thumbs.use_thumb(MAX_THUMBS as i64 + 9).is_some());
    }
}
