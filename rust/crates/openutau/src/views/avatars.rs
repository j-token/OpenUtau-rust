//! `SingerAvatarCache`: singer avatars decoded once and scaled to 100x100 for the track headers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::RenderImage;
use image::imageops::FilterType;
use openutau_core::ustx::SingerRef;

const SIZE: u32 = 100;

/// Keyed by the avatar file. The original keys by singer instance and also decodes off the UI
/// thread; an avatar of at most a few hundred pixels decodes here in about a millisecond.
#[derive(Default)]
pub struct AvatarCache {
    entries: RefCell<HashMap<String, Option<Arc<RenderImage>>>>,
}

impl AvatarCache {
    /// None when the singer is missing or has no usable image.
    pub fn get(&self, singer: &SingerRef) -> Option<Arc<RenderImage>> {
        if !singer.found() {
            return None;
        }
        let path = singer.avatar();
        let data = singer.avatar_data();
        if path.is_empty() && data.is_none() {
            return None;
        }
        self.entries
            .borrow_mut()
            .entry(path.clone())
            .or_insert_with(|| {
                let bytes = match data {
                    Some(bytes) => bytes.to_vec(),
                    None => std::fs::read(&path).ok()?,
                };
                decode(&bytes).inspect_err(|e| log::error!("Failed to decode avatar of {}: {e}", singer.name())).ok()
            })
            .clone()
    }
}

/// `Bitmap.CreateScaledBitmap(100, 100)`, as BGRA for GPUI.
fn decode(bytes: &[u8]) -> image::ImageResult<Arc<RenderImage>> {
    let mut rgba = image::load_from_memory(bytes)?.into_rgba8();
    if rgba.dimensions() != (SIZE, SIZE) {
        rgba = image::imageops::resize(&rgba, SIZE, SIZE, FilterType::CatmullRom);
    }
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}
