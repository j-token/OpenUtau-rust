//! `CustomTheme`: the theme files in the Themes folder and how their colors are read and written.

use std::path::{Path, PathBuf};

use gpui::Rgba;
use openutau_core::util::path_manager::PathManager;
use serde::{Deserialize, Serialize};

use crate::theme::Palette;

/// `CustomTheme.ThemeYaml`, with YamlDotNet's underscored names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeYaml {
    pub name: String,
    pub is_dark_mode: bool,
    pub transparency: String,
    pub background_color: String,
    pub background_color_pointer_over: String,
    pub background_color_pressed: String,
    pub background_color_disabled: String,
    pub foreground_color: String,
    pub foreground_color_pointer_over: String,
    pub foreground_color_pressed: String,
    pub foreground_color_disabled: String,
    pub border_color: String,
    pub border_color_pointer_over: String,
    pub system_accent_color: String,
    pub system_accent_color_light1: String,
    pub system_accent_color_dark1: String,
    pub neutral_accent_color: String,
    pub neutral_accent_color_pointer_over: String,
    pub accent_color1: String,
    pub accent_color2: String,
    pub accent_color3: String,
    pub tick_line_color: String,
    pub bar_number_color: String,
    pub final_pitch_color: String,
    pub track_background_alt_color: String,
    pub white_key_color_left: String,
    pub white_key_color_right: String,
    pub white_key_name_color: String,
    pub center_key_color_left: String,
    pub center_key_color_right: String,
    pub center_key_name_color: String,
    pub black_key_color_left: String,
    pub black_key_color_right: String,
    pub black_key_name_color: String,
}

impl Default for ThemeYaml {
    fn default() -> Self {
        let s = |value: &str| value.to_string();
        ThemeYaml {
            name: s("Custom YAML"),
            is_dark_mode: false,
            transparency: s("Transparent"),
            background_color: s("#FFFFFF"),
            background_color_pointer_over: s("#F0F0F0"),
            background_color_pressed: s("#E0E0E0"),
            background_color_disabled: s("#D0D0D0"),
            foreground_color: s("#000000"),
            foreground_color_pointer_over: s("#000000"),
            foreground_color_pressed: s("#202020"),
            foreground_color_disabled: s("#808080"),
            border_color: s("#707070"),
            border_color_pointer_over: s("#B0B0B0"),
            system_accent_color: s("#4EA6EA"),
            system_accent_color_light1: s("#90CAF9"),
            system_accent_color_dark1: s("#1E88E5"),
            neutral_accent_color: s("#ADA1B3"),
            neutral_accent_color_pointer_over: s("#948A99"),
            accent_color1: s("#4EA6EA"),
            accent_color2: s("#FF679D"),
            accent_color3: s("#E62E6E"),
            tick_line_color: s("#AFA3B5"),
            bar_number_color: s("#AFA3B5"),
            final_pitch_color: s("#C0C0C0"),
            track_background_alt_color: s("#F0F0F0"),
            white_key_color_left: s("Transparent"),
            white_key_color_right: s("Transparent"),
            white_key_name_color: s("#FF347c"),
            center_key_color_left: s("#FFDDE6"),
            center_key_color_right: s("#FFCEDC"),
            center_key_name_color: s("#FF347C"),
            black_key_color_left: s("#FF71A3"),
            black_key_color_right: s("#FF347C"),
            black_key_name_color: s("#FFFFFF"),
        }
    }
}

impl ThemeYaml {
    pub fn read(path: &Path) -> anyhow::Result<ThemeYaml> {
        let text = std::fs::read_to_string(path)?;
        Ok(serde_yaml::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))?)
    }

    /// The theme editor's save, which names `Encoding.UTF8` and so writes a byte order mark.
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        openutau_core::util::write_utf8_with_bom(path, &openutau_core::format::yaml_writer::to_string(self)?)?;
        Ok(())
    }

    /// A new theme file, written without an encoding and so without a byte order mark.
    pub fn create(&self, path: &Path) -> anyhow::Result<()> {
        let yaml = openutau_core::format::yaml_writer::to_string(self)?;
        std::fs::write(path, openutau_core::util::with_platform_newlines(&yaml).as_bytes())?;
        Ok(())
    }

    /// `ApplyTheme`: the CustomTheme.axaml colors, each replaced by the file's when it parses.
    pub fn palette(&self) -> Palette {
        let mut palette = Palette::custom_defaults();
        palette.is_dark_mode = self.is_dark_mode;
        let set = |target: &mut Rgba, value: &str| match parse_color(value) {
            Some(argb) => *target = rgba_of(argb),
            None => log::error!("Failed to parse color \"{value}\" in {} custom theme", self.name),
        };
        set(&mut palette.background, &self.background_color);
        set(&mut palette.background_pointer_over, &self.background_color_pointer_over);
        set(&mut palette.background_pressed, &self.background_color_pressed);
        set(&mut palette.background_disabled, &self.background_color_disabled);
        set(&mut palette.foreground, &self.foreground_color);
        set(&mut palette.foreground_pointer_over, &self.foreground_color_pointer_over);
        set(&mut palette.foreground_pressed, &self.foreground_color_pressed);
        set(&mut palette.foreground_disabled, &self.foreground_color_disabled);
        set(&mut palette.border, &self.border_color);
        set(&mut palette.border_pointer_over, &self.border_color_pointer_over);
        set(&mut palette.system_accent, &self.system_accent_color);
        set(&mut palette.system_accent_light1, &self.system_accent_color_light1);
        set(&mut palette.system_accent_dark1, &self.system_accent_color_dark1);
        set(&mut palette.neutral_accent, &self.neutral_accent_color);
        set(&mut palette.neutral_accent_pointer_over, &self.neutral_accent_color_pointer_over);
        set(&mut palette.accent1, &self.accent_color1);
        set(&mut palette.accent2, &self.accent_color2);
        set(&mut palette.accent3, &self.accent_color3);
        set(&mut palette.tick_line, &self.tick_line_color);
        set(&mut palette.bar_number, &self.bar_number_color);
        set(&mut palette.final_pitch, &self.final_pitch_color);
        set(&mut palette.track_background_alt, &self.track_background_alt_color);
        set(&mut palette.white_key.0, &self.white_key_color_left);
        set(&mut palette.white_key.1, &self.white_key_color_right);
        set(&mut palette.white_key_name, &self.white_key_name_color);
        set(&mut palette.center_key.0, &self.center_key_color_left);
        set(&mut palette.center_key.1, &self.center_key_color_right);
        set(&mut palette.center_key_name, &self.center_key_name_color);
        set(&mut palette.black_key.0, &self.black_key_color_left);
        set(&mut palette.black_key.1, &self.black_key_color_right);
        set(&mut palette.black_key_name, &self.black_key_name_color);
        palette
    }
}

/// `ListThemes`: each theme file by the name in it, numbered when two share a name.
pub fn list_themes() -> Vec<(String, PathBuf)> {
    let dir = PathManager::inst().themes_path();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::error!("Failed to create {}: {e}", dir.display());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    files.retain(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("yaml")));
    files.sort();
    let mut themes: Vec<(String, PathBuf)> = Vec::new();
    for path in files {
        let base_name = match ThemeYaml::read(&path) {
            Ok(yaml) => yaml.name,
            Err(e) => {
                log::error!("Failed to parse yaml in {}: {e:#}", path.display());
                continue;
            }
        };
        let mut name = base_name.clone();
        let mut duplicate = 1;
        while themes.iter().any(|(existing, _)| *existing == name) {
            name = format!("{base_name} ({duplicate})");
            duplicate += 1;
        }
        themes.push((name, path));
    }
    themes
}

pub fn theme_path(name: &str) -> Option<PathBuf> {
    list_themes().into_iter().find(|(theme, _)| theme == name).map(|(_, path)| path)
}

/// `CustomTheme.Load`: `None` when the theme is gone or unreadable, where the original falls
/// back to Light.
pub fn load(name: &str) -> Option<ThemeYaml> {
    let path = theme_path(name)?;
    ThemeYaml::read(&path).inspect_err(|e| log::error!("Failed to parse yaml in {}: {e:#}", path.display())).ok()
}

/// `OnCustomThemeCreate`'s file name: letters, digits and spaces, spaces as dashes, lowercase.
pub fn file_name_for(name: &str) -> String {
    let kept: String = name.chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect();
    format!("{}.yaml", kept.replace(' ', "-").to_lowercase())
}

pub fn rgba_of(argb: u32) -> Rgba {
    let channel = |shift: u32| ((argb >> shift) & 0xFF) as f32 / 255.0;
    Rgba { r: channel(16), g: channel(8), b: channel(0), a: channel(24) }
}

/// Avalonia `Color.TryParse`: `#RGB`, `#ARGB`, `#RRGGBB`, `#AARRGGBB` or a known color name.
pub fn parse_color(text: &str) -> Option<u32> {
    let text = text.trim();
    let Some(hex) = text.strip_prefix('#') else {
        return KNOWN_COLORS.iter().find(|(name, _)| name.eq_ignore_ascii_case(text)).map(|(_, argb)| *argb);
    };
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let expand = |nibbles: u32, count: u32| (0..count).rev().fold(0u32, |acc, i| (acc << 8) | ((nibbles >> (i * 4)) & 0xF) * 0x11);
    match hex.len() {
        3 => Some(0xFF00_0000 | expand(value, 3)),
        4 => Some(expand(value, 4)),
        6 => Some(0xFF00_0000 | value),
        8 => Some(value),
        _ => None,
    }
}

/// Avalonia `Color.ToString`: the known color's name, or `#aarrggbb`.
pub fn color_to_string(argb: u32) -> String {
    match KNOWN_COLORS.iter().find(|(_, known)| *known == argb) {
        Some((name, _)) => name.to_string(),
        None => format!("#{argb:08x}"),
    }
}

/// Avalonia `KnownColor`, in its declaration order; the first of two names for one value wins.
const KNOWN_COLORS: [(&str, u32); 141] = [
    ("Transparent", 0x00FFFFFF),
    ("AliceBlue", 0xFFF0F8FF),
    ("AntiqueWhite", 0xFFFAEBD7),
    ("Aqua", 0xFF00FFFF),
    ("Aquamarine", 0xFF7FFFD4),
    ("Azure", 0xFFF0FFFF),
    ("Beige", 0xFFF5F5DC),
    ("Bisque", 0xFFFFE4C4),
    ("Black", 0xFF000000),
    ("BlanchedAlmond", 0xFFFFEBCD),
    ("Blue", 0xFF0000FF),
    ("BlueViolet", 0xFF8A2BE2),
    ("Brown", 0xFFA52A2A),
    ("BurlyWood", 0xFFDEB887),
    ("CadetBlue", 0xFF5F9EA0),
    ("Chartreuse", 0xFF7FFF00),
    ("Chocolate", 0xFFD2691E),
    ("Coral", 0xFFFF7F50),
    ("CornflowerBlue", 0xFF6495ED),
    ("Cornsilk", 0xFFFFF8DC),
    ("Crimson", 0xFFDC143C),
    ("Cyan", 0xFF00FFFF),
    ("DarkBlue", 0xFF00008B),
    ("DarkCyan", 0xFF008B8B),
    ("DarkGoldenrod", 0xFFB8860B),
    ("DarkGray", 0xFFA9A9A9),
    ("DarkGreen", 0xFF006400),
    ("DarkKhaki", 0xFFBDB76B),
    ("DarkMagenta", 0xFF8B008B),
    ("DarkOliveGreen", 0xFF556B2F),
    ("DarkOrange", 0xFFFF8C00),
    ("DarkOrchid", 0xFF9932CC),
    ("DarkRed", 0xFF8B0000),
    ("DarkSalmon", 0xFFE9967A),
    ("DarkSeaGreen", 0xFF8FBC8F),
    ("DarkSlateBlue", 0xFF483D8B),
    ("DarkSlateGray", 0xFF2F4F4F),
    ("DarkTurquoise", 0xFF00CED1),
    ("DarkViolet", 0xFF9400D3),
    ("DeepPink", 0xFFFF1493),
    ("DeepSkyBlue", 0xFF00BFFF),
    ("DimGray", 0xFF696969),
    ("DodgerBlue", 0xFF1E90FF),
    ("Firebrick", 0xFFB22222),
    ("FloralWhite", 0xFFFFFAF0),
    ("ForestGreen", 0xFF228B22),
    ("Fuchsia", 0xFFFF00FF),
    ("Gainsboro", 0xFFDCDCDC),
    ("GhostWhite", 0xFFF8F8FF),
    ("Gold", 0xFFFFD700),
    ("Goldenrod", 0xFFDAA520),
    ("Gray", 0xFF808080),
    ("Green", 0xFF008000),
    ("GreenYellow", 0xFFADFF2F),
    ("Honeydew", 0xFFF0FFF0),
    ("HotPink", 0xFFFF69B4),
    ("IndianRed", 0xFFCD5C5C),
    ("Indigo", 0xFF4B0082),
    ("Ivory", 0xFFFFFFF0),
    ("Khaki", 0xFFF0E68C),
    ("Lavender", 0xFFE6E6FA),
    ("LavenderBlush", 0xFFFFF0F5),
    ("LawnGreen", 0xFF7CFC00),
    ("LemonChiffon", 0xFFFFFACD),
    ("LightBlue", 0xFFADD8E6),
    ("LightCoral", 0xFFF08080),
    ("LightCyan", 0xFFE0FFFF),
    ("LightGoldenrodYellow", 0xFFFAFAD2),
    ("LightGreen", 0xFF90EE90),
    ("LightGray", 0xFFD3D3D3),
    ("LightPink", 0xFFFFB6C1),
    ("LightSalmon", 0xFFFFA07A),
    ("LightSeaGreen", 0xFF20B2AA),
    ("LightSkyBlue", 0xFF87CEFA),
    ("LightSlateGray", 0xFF778899),
    ("LightSteelBlue", 0xFFB0C4DE),
    ("LightYellow", 0xFFFFFFE0),
    ("Lime", 0xFF00FF00),
    ("LimeGreen", 0xFF32CD32),
    ("Linen", 0xFFFAF0E6),
    ("Magenta", 0xFFFF00FF),
    ("Maroon", 0xFF800000),
    ("MediumAquamarine", 0xFF66CDAA),
    ("MediumBlue", 0xFF0000CD),
    ("MediumOrchid", 0xFFBA55D3),
    ("MediumPurple", 0xFF9370DB),
    ("MediumSeaGreen", 0xFF3CB371),
    ("MediumSlateBlue", 0xFF7B68EE),
    ("MediumSpringGreen", 0xFF00FA9A),
    ("MediumTurquoise", 0xFF48D1CC),
    ("MediumVioletRed", 0xFFC71585),
    ("MidnightBlue", 0xFF191970),
    ("MintCream", 0xFFF5FFFA),
    ("MistyRose", 0xFFFFE4E1),
    ("Moccasin", 0xFFFFE4B5),
    ("NavajoWhite", 0xFFFFDEAD),
    ("Navy", 0xFF000080),
    ("OldLace", 0xFFFDF5E6),
    ("Olive", 0xFF808000),
    ("OliveDrab", 0xFF6B8E23),
    ("Orange", 0xFFFFA500),
    ("OrangeRed", 0xFFFF4500),
    ("Orchid", 0xFFDA70D6),
    ("PaleGoldenrod", 0xFFEEE8AA),
    ("PaleGreen", 0xFF98FB98),
    ("PaleTurquoise", 0xFFAFEEEE),
    ("PaleVioletRed", 0xFFDB7093),
    ("PapayaWhip", 0xFFFFEFD5),
    ("PeachPuff", 0xFFFFDAB9),
    ("Peru", 0xFFCD853F),
    ("Pink", 0xFFFFC0CB),
    ("Plum", 0xFFDDA0DD),
    ("PowderBlue", 0xFFB0E0E6),
    ("Purple", 0xFF800080),
    ("Red", 0xFFFF0000),
    ("RosyBrown", 0xFFBC8F8F),
    ("RoyalBlue", 0xFF4169E1),
    ("SaddleBrown", 0xFF8B4513),
    ("Salmon", 0xFFFA8072),
    ("SandyBrown", 0xFFF4A460),
    ("SeaGreen", 0xFF2E8B57),
    ("SeaShell", 0xFFFFF5EE),
    ("Sienna", 0xFFA0522D),
    ("Silver", 0xFFC0C0C0),
    ("SkyBlue", 0xFF87CEEB),
    ("SlateBlue", 0xFF6A5ACD),
    ("SlateGray", 0xFF708090),
    ("Snow", 0xFFFFFAFA),
    ("SpringGreen", 0xFF00FF7F),
    ("SteelBlue", 0xFF4682B4),
    ("Tan", 0xFFD2B48C),
    ("Teal", 0xFF008080),
    ("Thistle", 0xFFD8BFD8),
    ("Tomato", 0xFFFF6347),
    ("Turquoise", 0xFF40E0D0),
    ("Violet", 0xFFEE82EE),
    ("Wheat", 0xFFF5DEB3),
    ("White", 0xFFFFFFFF),
    ("WhiteSmoke", 0xFFF5F5F5),
    ("Yellow", 0xFFFFFF00),
    ("YellowGreen", 0xFF9ACD32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_hex_colors_expand_each_digit() {
        assert_eq!(parse_color("#4AF"), Some(0xFF44AAFF));
        assert_eq!(parse_color("#84AF"), Some(0x8844AAFF));
    }

    #[test]
    fn known_names_parse_in_any_case() {
        assert_eq!(parse_color("transparent"), Some(0x00FFFFFF));
        assert_eq!(parse_color("Pink"), Some(0xFFFFC0CB));
        assert_eq!(parse_color("NotAColor"), None);
    }

    #[test]
    fn a_saved_color_is_its_known_name_or_eight_lowercase_hex_digits() {
        assert_eq!(color_to_string(0xFFFFFFFF), "White");
        assert_eq!(color_to_string(0xFF00FFFF), "Aqua");
        assert_eq!(color_to_string(0xFF4EA6EA), "#ff4ea6ea");
    }

    #[test]
    fn a_new_theme_file_name_keeps_letters_digits_and_dashes() {
        assert_eq!(file_name_for("My Theme #2!"), "my-theme-2.yaml");
    }

    #[test]
    fn a_theme_file_is_written_with_underscored_names() {
        let yaml = openutau_core::format::yaml_writer::to_string(&ThemeYaml { name: "Night".into(), ..ThemeYaml::default() }).unwrap();

        assert!(yaml.starts_with("name: Night\nis_dark_mode: false\ntransparency: Transparent\nbackground_color: '#FFFFFF'\n"), "{yaml}");
    }

    #[test]
    fn a_theme_saved_with_a_byte_order_mark_reads_back() {
        let dir = std::env::temp_dir().join(format!("ou-theme-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("night.yaml");

        ThemeYaml { name: "Night".into(), is_dark_mode: true, ..ThemeYaml::default() }.write(&path).unwrap();
        let theme = ThemeYaml::read(&path).unwrap();

        assert_eq!((theme.name.as_str(), theme.is_dark_mode), ("Night", true));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
