//! The singer's portrait behind the notes and the avatar at the piano roll's top left
//! (`NotesViewModel.LoadPortrait`).

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use gpui::RenderImage;
use image::imageops::FilterType;
use openutau_core::ustx::SingerRef;

pub struct Portrait {
    /// Already scaled to `width` x `height`, as `ResizePortrait` keeps only the scaled bitmap:
    /// a voicebank portrait can be thousands of pixels tall.
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub opacity: f32,
}

/// The images of the open part's singer, loaded again only when its files change.
#[derive(Default)]
pub struct SingerImages {
    portrait_source: Option<String>,
    pub portrait: Option<Portrait>,
    portrait_loading: Option<Receiver<Option<Portrait>>>,
    avatar_source: Option<String>,
    pub avatar: Option<Arc<gpui::Image>>,
}

impl SingerImages {
    pub fn update(&mut self, singer: Option<&SingerRef>, show_portrait: bool, show_icon: bool) {
        let avatar_source = singer.filter(|_| show_icon).map(|singer| singer.avatar()).filter(|path| !path.is_empty());
        if avatar_source != self.avatar_source {
            self.avatar = singer.zip(avatar_source.as_ref()).and_then(|(singer, _)| singer.avatar_data()).and_then(|bytes| image(&bytes));
            self.avatar_source = avatar_source;
        }

        let portrait_source = singer.filter(|_| show_portrait).map(|singer| singer.portrait()).filter(|path| !path.is_empty());
        if portrait_source != self.portrait_source {
            self.portrait = None;
            self.portrait_loading = singer.zip(portrait_source.as_ref()).map(|(singer, _)| start_loading_portrait(singer.clone()));
            self.portrait_source = portrait_source;
        }
        self.take_loaded_portrait();
    }

    /// Whether a portrait is still decoding; the view draws again until it is not.
    pub fn is_loading(&self) -> bool {
        self.portrait_loading.is_some()
    }

    fn take_loaded_portrait(&mut self) {
        let Some(loading) = &self.portrait_loading else {
            return;
        };
        match loading.try_recv() {
            Ok(portrait) => self.portrait = portrait,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {}
        }
        self.portrait_loading = None;
    }
}

/// `LoadPortrait` decodes on a worker (`Task.Run`), so a large portrait does not hold up the view.
fn start_loading_portrait(singer: SingerRef) -> Receiver<Option<Portrait>> {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("portrait-load".into()).spawn(move || {
        let _ = sender.send(load_portrait(&singer));
    });
    if let Err(e) = spawned {
        log::error!("Failed to start loading the portrait: {e}");
    }
    receiver
}

fn load_portrait(singer: &SingerRef) -> Option<Portrait> {
    let bytes = singer.load_portrait()?;
    let decoded = match image::load_from_memory(&bytes) {
        Ok(decoded) => decoded.into_rgba8(),
        Err(e) => {
            log::error!("Failed to load Portrait {}: {e}", singer.portrait());
            return None;
        }
    };
    let (width, height) = portrait_size(decoded.width(), decoded.height(), singer.portrait_height());
    let mut scaled = if (width, height) == decoded.dimensions() {
        decoded
    } else {
        image::imageops::resize(&decoded, width, height, FilterType::CatmullRom)
    };
    for pixel in scaled.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let image = Arc::new(RenderImage::new(vec![image::Frame::new(scaled)]));
    Some(Portrait { image, width: width as f32, height: height as f32, opacity: singer.portrait_opacity() })
}

/// `ResizePortrait`: to `portrait_height` when it is set, else down to 800 px when taller.
fn portrait_size(width: u32, height: u32, portrait_height: i32) -> (u32, u32) {
    let target_height = match portrait_height {
        0 if height > 800 => 800,
        0 => return (width, height),
        h => h.max(0) as u32,
    };
    let target_width = (target_height as f64 * width as f64 / height as f64).round() as u32;
    (target_width.max(1), target_height)
}

fn image(bytes: &[u8]) -> Option<Arc<gpui::Image>> {
    let format = match bytes {
        [0x89, b'P', b'N', b'G', ..] => gpui::ImageFormat::Png,
        [0xFF, 0xD8, ..] => gpui::ImageFormat::Jpeg,
        [b'G', b'I', b'F', ..] => gpui::ImageFormat::Gif,
        [b'B', b'M', ..] => gpui::ImageFormat::Bmp,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => gpui::ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(gpui::Image::from_bytes(format, bytes.to_vec())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tall_portrait_without_a_height_shrinks_to_800() {
        assert_eq!(portrait_size(1000, 1600, 0), (500, 800));
        assert_eq!(portrait_size(300, 600, 0), (300, 600));
        assert_eq!(portrait_size(300, 600, 300), (150, 300));
    }
}
