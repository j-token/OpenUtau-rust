//! The singer's portrait behind the notes and the avatar at the piano roll's top left
//! (`NotesViewModel.LoadPortrait`).

use std::sync::Arc;

use openutau_core::ustx::SingerRef;

pub struct Portrait {
    pub image: Arc<gpui::Image>,
    /// The size `ResizePortrait` scales it to.
    pub width: f32,
    pub height: f32,
    pub opacity: f32,
}

/// The images of the open part's singer, loaded again only when its files change.
#[derive(Default)]
pub struct SingerImages {
    portrait_source: Option<String>,
    pub portrait: Option<Portrait>,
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
            self.portrait = singer.zip(portrait_source.as_ref()).and_then(|(singer, _)| load_portrait(singer));
            self.portrait_source = portrait_source;
        }
    }
}

fn load_portrait(singer: &SingerRef) -> Option<Portrait> {
    let bytes = singer.load_portrait()?;
    let (width, height) = image_size(&bytes)?;
    let (width, height) = portrait_size(width, height, singer.portrait_height());
    Some(Portrait { image: image(&bytes)?, width: width as f32, height: height as f32, opacity: singer.portrait_opacity() })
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

/// The pixel size from the header of a PNG, JPEG, GIF or BMP file.
fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be32 = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let be16 = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as u32);
    let le16 = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as u32);
    let le32 = |at: usize| Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?).unsigned_abs());
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some((be32(16)?, be32(20)?)),
        [b'G', b'I', b'F', ..] => Some((le16(6)?, le16(8)?)),
        [b'B', b'M', ..] => Some((le32(18)?, le32(22)?)),
        [0xFF, 0xD8, ..] => {
            let mut at = 2;
            loop {
                if *bytes.get(at)? != 0xFF {
                    return None;
                }
                let marker = *bytes.get(at + 1)?;
                let is_frame = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
                if is_frame {
                    return Some((be16(at + 7)?, be16(at + 5)?));
                }
                at += 2 + be16(at + 2)? as usize;
            }
        }
        _ => None,
    }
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

    #[test]
    fn the_size_comes_from_a_png_header() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());

        assert_eq!(image_size(&png), Some((640, 480)));
    }
}
