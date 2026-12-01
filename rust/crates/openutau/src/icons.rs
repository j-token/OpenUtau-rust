//! Vector icons of the main window, from the `Path Data` of the XAML, served to gpui's
//! `svg()` element as single-path SVG documents.
//!
//! Avalonia `Path` geometry is drawn unscaled (Stretch None) in a box of the given size,
//! and parsed path data fills with the even-odd rule, so the documents keep both.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

use crate::piano_roll_icons;

pub struct Icon {
    pub name: &'static str,
    pub width: f32,
    pub height: f32,
    pub view_box: (f32, f32, f32, f32),
    pub data: &'static str,
}

const fn icon(name: &'static str, size: f32, data: &'static str) -> Icon {
    Icon { name, width: size, height: size, view_box: (0.0, 0.0, size, size), data }
}

pub const SEEK_START: Icon = icon("seek-start", 18.0, "M5.35 4.3H7.44V13.7H5.35ZM7.44 9L12.65 4.3V13.7Z");
pub const PLAY: Icon = icon("play", 18.0, "M5.35 4.3L12.65 9.01L5.35 13.7Z");
pub const PAUSE: Icon = icon("pause", 18.0, "M5.35 4.3H7.78V13.7H5.35ZM10.22 4.3H12.65V13.7H10.22Z");
pub const SEEK_END: Icon = icon("seek-end", 18.0, "M5.35 4.3L10.56 9L5.35 13.7ZM10.56 4.3H12.65V13.7H10.56Z");
pub const LOOP: Icon = icon(
    "loop",
    18.0,
    "M5.19 4.86H11.11V2.8l2.53 3.09-2.53 3.1V6.93H6.05V8.99H4.35V6.93c0-1.14.34-2.07.84-2.07ZM12.81 13.13H6.88v2.07L4.35 12.1l2.53-3.1V11.06h5.08V8.99H13.65v2.07c0 1.14-.34 2.07-.84 2.07Z",
);
pub const METRONOME: Icon = icon(
    "metronome",
    18.0,
    "M7.93 4.3a.43.34 0 0 0-.41.25L4.33 13.25a.43.34 0 0 0 .41.45h8.5a.43.34 0 0 0 .41-.45L12.32 9.65l-1.89 1.36c-.09.56-.7 1.02-1.42 1.02-.78 0-1.44-.54-1.44-1.18 0-.64.66-1.18 1.44-1.18.01 0 .02 0 .03 0l2.61-1.85-1.2-3.27a.43.34 0 0 0-.41-.25ZM14.65 6.13a.8.66 0 0 0-.48.16L9.13 9.92a1.17.95 0 0 0-1.17.95 1.17.95 0 0 0 1.17.95 1.17.95 0 0 0 1.16-.9l5.06-3.65a.8.66 0 0 0 .07-.92.8.66 0 0 0-.66-.22Z",
);
pub const MUTE: Icon = icon(
    "mute",
    18.0,
    "M6.87 13.92H5.52v-9.83h1.74l1.28 4.01.43 1.53h.06l.44-1.53 1.27-4.01h1.74v9.83H11.1v-4.43q0-.38.03-.88.03-.5.07-1.04.04-.54.07-1.02.04-.48.07-.83H11.3l-.62 2.12-1.24 3.47H8.51L7.28 7.84 6.68 5.73H6.63q.05.34.09.82.04.48.07 1.02.03.54.06 1.04.03.5.03.88v4.43z",
);
pub const SOLO: Icon = icon(
    "solo",
    18.0,
    "M5.41 12.64l.87-1.02q.57.52 1.29.85.72.32 1.53.32.93 0 1.44-.39.51-.39.51-.99 0-.48-.22-.76-.23-.29-.61-.49-.39-.19-.88-.38l-1.38-.62q-.49-.2-.98-.52-.49-.32-.8-.82-.32-.51-.32-1.22 0-.77.42-1.38.42-.61 1.17-.96.75-.35 1.73-.35.91 0 1.7.34.8.34 1.37.89l-.78.96q-.48-.42-1.04-.65-.56-.24-1.33-.24-.77 0-1.25.35-.47.35-.47.95 0 .43.24.7.25.27.65.45.39.18.81.36l1.34.59q.61.23 1.1.57.49.34.77.84.29.49.29 1.21 0 .8-.43 1.45-.42.65-1.23 1.03-.8.39-1.91.39-1.05 0-1.98-.4z",
);
pub const SETTINGS: Icon = icon(
    "settings",
    18.0,
    "M9.001425 11.34a2.35 2.35 0 0 1-2.34-2.34 2.35 2.35 0 0 1 2.34-2.34 2.35 2.35 0 0 1 2.35 2.34 2.35 2.35 0 0 1-2.35 2.35m4.98-1.7a5.2 5.2 0 0 0 0-1.32l1.41-1.1c.13-.1.16-.27.08-.42l-1.34-2.32a.33.33 0 0 0-.4-.15l-1.67.67a4.86 4.86 0 0 0-1.14-.65l-.25-1.78a.34.34 0 0 0-.33-.28h-2.68c-.17 0-.3.12-.33.28l-.25 1.78c-.42.16-.79.4-1.14.65l-1.66-.67a.33.33 0 0 0-.41.15l-1.34 2.32a.33.33 0 0 0 .08.43l1.41 1.09a5.73 5.73 0 0 0 0 1.32l-1.41 1.11a.33.33 0 0 0-.08.43l1.34 2.32c.08.15.26.2.4 0.15l1.67-.68c.35.27.71.5 1.14.66l.25 1.78c.02.16.16.28.33.28h2.68c.17 0 .3-.12.33-.28l.25-1.78c.42-.17.79-.4 1.14-.66l1.66.68c.15.05.33 0 .41-.15l1.34-2.32a.34.34 0 0 0-.08-.43l-1.41-1.1z",
);
pub const MIX_FX: Icon = icon(
    "mixfx",
    18.0,
    "M6.76 4.72c-.63 0-1.13.11-1.52.32-.39.22-.68.51-.87.89-.18.37-.28.78-.28 1.24v1.53 4.58h1.77V7.16c0-.36.09-.63.27-.8.19-.16.47-.25.84-.25.23 0 .45.02.66.06.2.04.4.1.59.17l.34-1.3c-.25-.08-.53-.15-.83-.22-.31-.07-.63-.1-.97-.1zm-2.67 3.98-.02-1.38-1.55.08v1.3zm1.81-1.38-.03 1.38h2.04V7.32zm3.41 0 1.93 2.86-2.06 3.1h1.85l.59-.99c.08-.17.18-.35.27-.52.1-.17.19-.34.28-.51h.05c.11.17.22.34.34.52.11.17.23.34.34.51l.68.99h1.9l-2.06-2.9 1.94-3.06h-1.85l-.53.96c-.07.16-.15.33-.24.51-.09.17-.18.35-.25.51h-.05c-.09-.16-.2-.33-.31-.51-.11-.17-.21-.34-.31-.51l-.61-.96z",
);
pub const ADD_TRACK: Icon = icon("add-track", 24.0, "M10.61,13.43H2.28V10.57H10.61V2H13.39V10.57H21.72V13.43H13.39V22H10.61Z");
/// The singer menu button of SingersDialog.axaml, in its own 24 px coordinates.
pub const GEAR: Icon = icon(
    "gear",
    24.0,
    "M12,15.5A3.5,3.5 0 0,1 8.5,12A3.5,3.5 0 0,1 12,8.5A3.5,3.5 0 0,1 15.5,12A3.5,3.5 0 0,1 12,15.5M19.43,12.97C19.47,12.65 19.5,12.33 19.5,12C19.5,11.67 19.47,11.34 19.43,11L21.54,9.37C21.73,9.22 21.78,8.95 21.66,8.73L19.66,5.27C19.54,5.05 19.27,4.96 19.05,5.05L16.56,6.05C16.04,5.66 15.5,5.32 14.87,5.07L14.5,2.42C14.46,2.18 14.25,2 14,2H10C9.75,2 9.54,2.18 9.5,2.42L9.13,5.07C8.5,5.32 7.96,5.66 7.44,6.05L4.95,5.05C4.73,4.96 4.46,5.05 4.34,5.27L2.34,8.73C2.21,8.95 2.27,9.22 2.46,9.37L4.57,11C4.53,11.34 4.5,11.67 4.5,12C4.5,12.33 4.53,12.65 4.57,12.97L2.46,14.63C2.27,14.78 2.21,15.05 2.34,15.27L4.34,18.73C4.46,18.95 4.73,19.03 4.95,18.95L7.44,17.94C7.96,18.34 8.5,18.68 9.13,18.93L9.5,21.58C9.54,21.82 9.75,22 10,22H14C14.25,22 14.46,21.82 14.5,21.58L14.87,18.93C15.5,18.67 16.04,18.34 16.56,17.94L19.05,18.95C19.27,19.03 19.54,18.95 19.66,18.73L21.66,15.27C21.78,15.05 21.73,14.78 21.54,14.63L19.43,12.97Z",
);
/// The mel zoom toggle of the oto view.
pub const MAGNIFY: Icon = icon(
    "magnify",
    24.0,
    "M9.5,3A6.5,6.5 0 0,1 16,9.5C16,11.11 15.41,12.59 14.44,13.73L14.71,14H15.5L20.5,19L19,20.5L14,15.5V14.71L13.73,14.44C12.59,15.41 11.11,16 9.5,16A6.5,6.5 0 0,1 3,9.5A6.5,6.5 0 0,1 9.5,3M9.5,5C7,5 5,7 5,9.5C5,12 7,14 9.5,14C12,14 14,12 14,9.5C14,7 12,5 9.5,5Z",
);
/// The play triangle of the oto view's play button, 7 by 13.
pub const PLAY_FILE: Icon = Icon { name: "play-file", width: 7.0, height: 13.0, view_box: (0.0, 0.0, 7.0, 13.0), data: "M 0 0 L 7 6.5 L 0 13 Z" };
/// Stretch Uniform into 14x14: the view box is the geometry's bounds.
pub const WARNING: Icon = Icon {
    name: "warning",
    width: 14.0,
    height: 14.0,
    view_box: (1.0, 2.0, 22.0, 19.0),
    data: "M13,14H11V10H13M13,18H11V16H13M1,21H23L12,2L1,21Z",
};
/// The submenu chevron as the original draws it: a 1 px stroke, 5.5 wide and 11 tall.
pub const CHEVRON: Icon = Icon {
    name: "chevron",
    width: 6.2,
    height: 11.0,
    view_box: (0.0, 0.0, 6.2, 11.0),
    data: "M0,0.7 L0.7,0 L6.2,5.5 L0.7,11 L0,10.3 L4.8,5.5 Z",
};
/// Fluent's ScrollBar line button arrows.
pub const SCROLL_LEFT: Icon = icon("scroll-left", 20.0, "M 0 10 L 20 0 L 20 20 Z");
pub const SCROLL_RIGHT: Icon = icon("scroll-right", 20.0, "M 20 10 L 0 0 L 0 20 Z");
pub const SCROLL_UP: Icon = icon("scroll-up", 20.0, "M 0 20 L 20 20 L 10 0 Z");
pub const SCROLL_DOWN: Icon = icon("scroll-down", 20.0, "M 0 0 L 20 0 L 10 20 Z");

const ALL: &[&Icon] = &[
    &SEEK_START, &PLAY, &PAUSE, &SEEK_END, &LOOP, &METRONOME, &MUTE, &SOLO, &SETTINGS, &MIX_FX, &ADD_TRACK,
    &GEAR, &MAGNIFY, &PLAY_FILE, &WARNING, &CHEVRON, &SCROLL_LEFT, &SCROLL_RIGHT, &SCROLL_UP, &SCROLL_DOWN,
];

impl Icon {
    pub fn path(&self) -> SharedString {
        format!("icons/{}.svg", self.name).into()
    }

    fn svg_document(&self) -> String {
        let (x, y, w, h) = self.view_box;
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="{x} {y} {w} {h}"><path fill-rule="evenodd" d="{}"/></svg>"#,
            self.width, self.height, self.data
        )
    }
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let Some(name) = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")) else {
            return Ok(None);
        };
        let document = ALL
            .iter()
            .find(|icon| icon.name == name)
            .map(|icon| icon.svg_document())
            .or_else(|| piano_roll_icons::ALL.iter().find(|glyph| glyph.name == name).map(|glyph| glyph.svg_document()));
        Ok(document.map(|document| Cow::Owned(document.into_bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let paths = ALL.iter().map(|icon| icon.path()).chain(piano_roll_icons::ALL.iter().map(|glyph| glyph.path()));
        Ok(paths.filter(|p| p.starts_with(path)).collect())
    }
}
