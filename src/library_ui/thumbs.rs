//! Thumbnails: decoding on a background thread and keeping a bounded cache.

use super::*;

/// Thumbnail textures, and the loader that decodes them.
#[derive(Default)]
pub(super) struct Thumbs {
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

impl LibraryView {
    /// Texture for `id` if loaded, marking it as used this frame.
    pub(super) fn use_thumb(&mut self, id: i64) -> Option<egui::TextureId> {
        let frame = self.thumbs.frame;
        self.thumbs.cache.get_mut(&id).map(|(_, t, used)| {
            *used = frame;
            t.id()
        })
    }

    /// Drops the least recently drawn textures beyond [`MAX_THUMBS`].
    /// Never drops one drawn this frame.
    pub(super) fn evict_thumbs(&mut self) {
        self.thumbs.frame += 1;
        if self.thumbs.cache.len() <= MAX_THUMBS {
            return;
        }
        let mut by_age: Vec<(u64, i64)> = self.thumbs.cache.iter().map(|(id, (_, _, used))| (*used, *id)).collect();
        by_age.sort_unstable();
        let excess = self.thumbs.cache.len() - MAX_THUMBS;
        let current = self.thumbs.frame - 1;
        for (used, id) in by_age.into_iter().take(excess) {
            if used >= current {
                break;
            }
            self.thumbs.cache.remove(&id);
        }
    }

    /// Asks the loader for the thumbnail of `id`, unless it's here, failed
    /// or already asked for. The loader repaints when one is ready; a
    /// thumbnail that found the queue full is asked for again then.
    pub(super) fn ensure_thumb(&mut self, ctx: &egui::Context, id: i64) {
        if self.thumbs.cache.contains_key(&id) || self.thumbs.failed.contains(&id) {
            return;
        }
        let Some(path) = self.video(id).and_then(|v| v.thumb.clone()) else { return };
        let loader = self.thumbs.loader.get_or_insert_with(|| ThumbLoader::start(ctx.clone()));
        loader.request(id, path);
    }

    /// Takes the decoded thumbnails and uploads them as textures.
    pub(super) fn receive_thumbs(&mut self, ctx: &egui::Context) {
        let Some(loader) = &mut self.thumbs.loader else { return };
        for (id, path, image) in loader.take() {
            // The library may have reloaded meanwhile: the video gone, or its thumbnail remade.
            if self.videos.get(self.index.get(&id).copied().unwrap_or(usize::MAX)).and_then(|v| v.thumb.as_ref()) != Some(&path) {
                continue;
            }
            match image {
                Some(image) => {
                    let texture = ctx.load_texture(format!("thumb-{id}"), image, egui::TextureOptions::LINEAR);
                    self.thumbs.cache.insert(id, (path, texture, self.thumbs.frame));
                }
                None => {
                    self.thumbs.failed.insert(id);
                }
            }
        }
    }
}
