//! Colors, brushes and track colors of `OpenUtau/Colors` and `ThemeManager.cs`.

use gpui::{rgb, rgba, Hsla, Rgba};

/// The `<Color>` resources of LightTheme.axaml / DarkTheme.axaml / CustomTheme.axaml.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub is_dark_mode: bool,
    pub background: Rgba,
    pub background_pointer_over: Rgba,
    pub background_pressed: Rgba,
    pub background_disabled: Rgba,
    pub foreground: Rgba,
    pub foreground_pointer_over: Rgba,
    pub foreground_pressed: Rgba,
    pub foreground_disabled: Rgba,
    pub border: Rgba,
    pub border_pointer_over: Rgba,
    pub system_accent: Rgba,
    pub system_accent_light1: Rgba,
    pub system_accent_dark1: Rgba,
    pub neutral_accent: Rgba,
    pub neutral_accent_pointer_over: Rgba,
    pub accent1: Rgba,
    pub accent2: Rgba,
    pub accent3: Rgba,
    pub tick_line: Rgba,
    pub bar_number: Rgba,
    pub final_pitch: Rgba,
    pub track_background_alt: Rgba,
    pub warning: Rgba,
    /// Left and right stops of the piano keyboard's gradient brushes, and the key name colors.
    pub white_key: (Rgba, Rgba),
    pub white_key_name: Rgba,
    pub center_key: (Rgba, Rgba),
    pub center_key_name: Rgba,
    pub black_key: (Rgba, Rgba),
    pub black_key_name: Rgba,
}

const TRANSPARENT: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

impl Palette {
    pub fn light() -> Self {
        Palette {
            is_dark_mode: false,
            background: rgb(0xFFFFFF),
            background_pointer_over: rgb(0xF0F0F0),
            background_pressed: rgb(0xE0E0E0),
            background_disabled: rgb(0xD0D0D0),
            foreground: rgb(0x000000),
            foreground_pointer_over: rgb(0x000000),
            foreground_pressed: rgb(0x202020),
            foreground_disabled: rgb(0x808080),
            border: rgb(0xC4C4C4),
            border_pointer_over: rgb(0xB0B0B0),
            system_accent: rgb(0x4EA6EA),
            system_accent_light1: rgb(0x90CAF9),
            system_accent_dark1: rgb(0x1E88E5),
            neutral_accent: rgb(0xADA1B3),
            neutral_accent_pointer_over: rgb(0x948A99),
            accent1: rgb(0x4EA6EA),
            accent2: rgb(0xFF679D),
            accent3: rgb(0xE62E6E),
            tick_line: rgb(0xAFA3B5),
            bar_number: rgb(0xAFA3B5),
            final_pitch: rgb(0xC0C0C0),
            track_background_alt: rgb(0xF0F0F0),
            warning: rgb(0xFFF4CE),
            white_key: (TRANSPARENT, TRANSPARENT),
            white_key_name: rgb(0xFF347C),
            center_key: (rgb(0xFFDDE6), rgb(0xFFCEDC)),
            center_key_name: rgb(0xFF347C),
            black_key: (rgb(0xFF71A3), rgb(0xFF347C)),
            black_key_name: rgb(0xFFFFFF),
        }
    }

    pub fn dark() -> Self {
        Palette {
            is_dark_mode: true,
            background: rgb(0x26232C),
            background_pointer_over: rgb(0x36313F),
            background_pressed: rgb(0x484255),
            background_disabled: rgb(0x2C2933),
            foreground: rgb(0xCDCAD4),
            foreground_pointer_over: rgb(0xE9E6F0),
            foreground_pressed: rgb(0xFFFFFF),
            foreground_disabled: rgb(0x7E778C),
            border: rgb(0x544E60),
            border_pointer_over: rgb(0x878096),
            system_accent: rgb(0x4EA6EA),
            system_accent_light1: rgb(0x90CAF9),
            system_accent_dark1: rgb(0x1E88E5),
            neutral_accent: rgb(0x878096),
            neutral_accent_pointer_over: rgb(0xB0ABBC),
            accent1: rgb(0x4EA6EA),
            accent2: rgb(0xFF679D),
            accent3: rgb(0xE62E6E),
            tick_line: rgb(0x615B73),
            bar_number: rgb(0xB0ABBC),
            final_pitch: rgb(0xC0BACD),
            track_background_alt: rgb(0x302C38),
            warning: rgb(0x433519),
            white_key: (rgb(0xCC527C), rgb(0xFF4D8B)),
            white_key_name: rgb(0xFFFFFF),
            center_key: (rgb(0xCCA5B0), rgb(0xFFCEDC)),
            center_key_name: rgb(0xFF4D8B),
            black_key: (TRANSPARENT, TRANSPARENT),
            black_key_name: rgb(0xCDCAD4),
        }
    }

    /// CustomTheme.axaml before a custom theme file is applied. It has no `WarningColor`, so the
    /// `WarningBrush` that binds it paints nothing.
    pub fn custom_defaults() -> Self {
        Palette { border: rgb(0x707070), warning: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }, ..Palette::light() }
    }

    /// `App.SetTheme`. While the theme editor is open its colors apply instead, as it writes
    /// them straight into the app's resources.
    pub fn for_theme_name(name: &str) -> Self {
        if let Some(edited) = *EDITED_PALETTE.lock() {
            return edited;
        }
        match name {
            "Light" => Palette::light(),
            "Dark" => Palette::dark(),
            _ => crate::custom_theme::load(name).map_or_else(Palette::custom_defaults, |yaml| yaml.palette()),
        }
    }
}

static EDITED_PALETTE: parking_lot::Mutex<Option<Palette>> = parking_lot::Mutex::new(None);

/// The theme editor's colors, or `None` once it closes.
pub fn set_edited_palette(palette: Option<Palette>) {
    *EDITED_PALETTE.lock() = palette;
}

pub fn with_opacity(color: Rgba, opacity: f32) -> Rgba {
    Rgba { a: color.a * opacity, ..color }
}

/// The brushes of Brushes.axaml that the main window uses, resolved for one palette.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub palette: Palette,
    pub is_dark_mode: bool,
    /// SystemControlBackgroundAltHighBrush / SystemRegionBrush / MenuFlyoutPresenterBackground.
    pub background: Rgba,
    pub background_semi: Rgba,
    pub background_pointer_over: Rgba,
    /// SystemControlForegroundBaseHighBrush.
    pub foreground: Rgba,
    pub foreground_secondary: Rgba,
    pub foreground_disabled: Rgba,
    pub menu_border: Rgba,
    /// SystemControlHighlightBaseMediumHighBrush, used by menu separators.
    pub separator: Rgba,
    pub tick_line: Rgba,
    pub tick_line_low: Rgba,
    pub bar_number: Rgba,
    pub track_background_alt: Rgba,
    pub neutral_accent: Rgba,
    pub neutral_accent_semi: Rgba,
    pub neutral_accent_semi2: Rgba,
    pub neutral_accent_pointer_over: Rgba,
    pub accent1: Rgba,
    pub accent1_semi: Rgba,
    pub accent2: Rgba,
    pub accent2_semi: Rgba,
    pub system_accent: Rgba,
    /// ButtonBackgroundPointerOver: ForegroundColorPressed at 0.25.
    pub button_background_pointer_over: Rgba,
    /// Fluent ButtonBackground (SystemControlBackgroundBaseLowBrush).
    pub button_background: Rgba,
    pub warning_icon: Rgba,
}

impl Theme {
    pub fn new(palette: Palette) -> Self {
        Theme {
            palette,
            is_dark_mode: palette.is_dark_mode,
            background: palette.background,
            background_semi: with_opacity(palette.background, 0.5),
            background_pointer_over: palette.background_pointer_over,
            foreground: palette.foreground,
            foreground_secondary: with_opacity(palette.foreground, 0.65),
            foreground_disabled: palette.foreground_disabled,
            menu_border: palette.border,
            separator: palette.border_pointer_over,
            tick_line: palette.tick_line,
            tick_line_low: with_opacity(palette.tick_line, 0.5),
            bar_number: palette.bar_number,
            track_background_alt: palette.track_background_alt,
            neutral_accent: palette.neutral_accent,
            neutral_accent_semi: with_opacity(palette.neutral_accent, 0.5),
            neutral_accent_semi2: with_opacity(palette.neutral_accent, 0.25),
            neutral_accent_pointer_over: palette.neutral_accent_pointer_over,
            accent1: palette.accent1,
            accent1_semi: with_opacity(palette.accent1, 0.5),
            accent2: palette.accent2,
            accent2_semi: with_opacity(palette.accent2, 0.5),
            system_accent: palette.system_accent,
            button_background_pointer_over: with_opacity(palette.foreground_pressed, 0.25),
            button_background: palette.background_pointer_over,
            warning_icon: rgb(0xE8A317),
        }
    }

    pub fn for_theme_name(name: &str) -> Self {
        Theme::new(Palette::for_theme_name(name))
    }
}

/// `ThemeManager.TrackColors`.
#[derive(Clone, Copy, Debug)]
pub struct TrackColor {
    pub name: &'static str,
    pub accent: Rgba,
    pub accent_dark: Rgba,
    pub accent_light: Rgba,
    pub accent_center_key: Rgba,
}

impl TrackColor {
    pub fn accent_light_semi(&self) -> Rgba {
        with_opacity(self.accent_light, 0.5)
    }
}

const fn track_color(name: &'static str, accent: u32, dark: u32, light: u32, center_key: u32) -> TrackColor {
    TrackColor {
        name,
        accent: hex(accent),
        accent_dark: hex(dark),
        accent_light: hex(light),
        accent_center_key: hex(center_key),
    }
}

const fn hex(value: u32) -> Rgba {
    Rgba {
        r: ((value >> 16) & 0xFF) as f32 / 255.0,
        g: ((value >> 8) & 0xFF) as f32 / 255.0,
        b: (value & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

pub static TRACK_COLORS: [TrackColor; 18] = [
    track_color("Pink", 0xF06292, 0xEC407A, 0xF48FB1, 0xFAC7D8),
    track_color("Red", 0xEF5350, 0xE53935, 0xE57373, 0xF2B9B9),
    track_color("Orange", 0xFF8A65, 0xFF7043, 0xFFAB91, 0xFFD5C8),
    track_color("Yellow", 0xFBC02D, 0xF9A825, 0xFDD835, 0xFEF1B6),
    track_color("Light Green", 0xCDDC39, 0xC0CA33, 0xDCE775, 0xF2F7CE),
    track_color("Green", 0x66BB6A, 0x43A047, 0xA5D6A7, 0xD2EBD3),
    track_color("Light Blue", 0x4FC3F7, 0x29B6F6, 0x81D4FA, 0xC0EAFD),
    track_color("Blue", 0x4EA6EA, 0x1E88E5, 0x90CAF9, 0xC8E5FC),
    track_color("Purple", 0xBA68C8, 0xAB47BC, 0xCE93D8, 0xE7C9EC),
    track_color("Pink2", 0xE91E63, 0xC2185B, 0xF06292, 0xF8B1C9),
    track_color("Red2", 0xD32F2F, 0xB71C1C, 0xEF5350, 0xF7A9A8),
    track_color("Orange2", 0xFF5722, 0xE64A19, 0xFF7043, 0xFFB8A1),
    track_color("Yellow2", 0xFF8F00, 0xFF7F00, 0xFFB300, 0xFFE097),
    track_color("Light Green2", 0xAFB42B, 0x9E9D24, 0xCDDC39, 0xE6EE9C),
    track_color("Green2", 0x2E7D32, 0x1B5E20, 0x43A047, 0xA1D0A3),
    track_color("Light Blue2", 0x1976D2, 0x0D47A1, 0x2196F3, 0x90CBF9),
    track_color("Blue2", 0x3949AB, 0x283593, 0x5C6BC0, 0xAEB5E0),
    track_color("Purple2", 0x7B1FA2, 0x4A148C, 0xAB47BC, 0xD5A3DE),
];

/// `ThemeManager.GetTrackColor`: unknown names are Blue.
pub fn track_color_by_name(name: &str) -> &'static TrackColor {
    TRACK_COLORS
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| TRACK_COLORS.iter().find(|c| c.name == "Blue").unwrap())
}

pub fn white() -> Rgba {
    rgb(0xFFFFFF)
}

pub fn argb(a: u8, r: u8, g: u8, b: u8) -> Rgba {
    rgba(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | a as u32)
}

pub fn hsla(color: Rgba) -> Hsla {
    color.into()
}

/// `ui.fontfamily` of Strings.axaml, with the language overrides of ja-JP, zh-CN and th-TH.
pub fn ui_font_family(strings: &crate::i18n::Strings) -> &'static str {
    let families = strings.try_get("ui.fontfamily").unwrap_or("Segoe UI");
    let installed = ["Meiryo UI", "Microsoft YaHei UI", "Segoe UI"];
    families
        .split(',')
        .map(str::trim)
        .find(|f| installed.contains(f))
        .unwrap_or("Segoe UI")
}

/// The original shapes with HarfBuzz, which kerns. gpui gives DirectWrite an empty typography
/// for a font that names no features, and DirectWrite then lays the glyphs out unkerned.
pub fn font_features() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("kern".into(), 1)]))
}

pub fn kerned_font(family: impl Into<gpui::SharedString>) -> gpui::Font {
    gpui::Font { features: font_features(), ..gpui::font(family) }
}

pub trait UiFont: gpui::Styled + Sized {
    /// `font_family`, kerned as the original is, for this element and the text inside it.
    fn ui_font(mut self, family: impl Into<gpui::SharedString>) -> Self {
        let text = self.text_style().get_or_insert_with(Default::default);
        text.font_family = Some(family.into());
        text.font_features = Some(font_features());
        self
    }
}

impl<T: gpui::Styled> UiFont for T {}

pub mod font_size {
    /// Styles.axaml: TextBlock, Button, MenuItem, ComboBox.
    pub const UI: f32 = 12.0;
    /// Border.playback TextBlock.
    pub const PLAYBACK: f32 = 11.0;
    /// TickBackground bar numbers, tempos and time signatures.
    pub const TICK: f32 = 10.0;
    /// Track header volume and pan values.
    pub const FADER_VALUE: f32 = 9.0;
}

/// Segoe UI ascent + descent over its em size: the line box height Avalonia gives a
/// single text line, so text sits where it does in the original.
pub const LINE_HEIGHT_RATIO: f32 = (2210.0 + 514.0) / 2048.0;
pub const ASCENT_RATIO: f32 = 2210.0 / 2048.0;

pub fn line_height(font_size: f32) -> f32 {
    font_size * LINE_HEIGHT_RATIO
}
