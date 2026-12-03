//! UI strings from `OpenUtau/Strings/*.axaml`, embedded at build time.
//!
//! Lookup follows the Avalonia resource merge of `App.SetLanguage`: the selected
//! language first, then en-US (`Strings.axaml`), then the key itself.

include!(concat!(env!("OUT_DIR"), "/strings.rs"));

pub const FALLBACK_LANGUAGE: &str = "en-US";

type Table = &'static [(&'static str, &'static str)];

#[derive(Clone, Copy)]
pub struct Strings {
    language: &'static str,
    selected: Option<Table>,
    fallback: Table,
}

fn table(language: &str) -> Option<(&'static str, Table)> {
    TABLES.iter().find(|(name, _)| *name == language).map(|(name, table)| (*name, *table))
}

fn lookup(table: Table, key: &str) -> Option<&'static str> {
    table.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|i| table[i].1)
}

impl Strings {
    /// Only languages registered in App.axaml can be selected, as in `App.GetLanguages`.
    pub fn new(language: &str) -> Self {
        let (_, fallback) = table(FALLBACK_LANGUAGE).expect("Strings.axaml is embedded");
        let selected = REGISTERED_LANGUAGES
            .contains(&language)
            .then(|| table(language))
            .flatten();
        match selected {
            Some((name, table)) => Strings { language: name, selected: Some(table), fallback },
            None => Strings { language: FALLBACK_LANGUAGE, selected: None, fallback },
        }
    }

    /// The preferred language when registered, else the system UI language, else en-US
    /// (`App.InitializeCulture`).
    pub fn for_preferences(preferred: &str) -> Self {
        if REGISTERED_LANGUAGES.contains(&preferred) {
            return Strings::new(preferred);
        }
        Strings::new(&system_ui_language().unwrap_or_default())
    }

    pub fn language(&self) -> &'static str {
        self.language
    }

    pub fn try_get(&self, key: &str) -> Option<&'static str> {
        self.selected
            .and_then(|table| lookup(table, key))
            .or_else(|| lookup(self.fallback, key))
    }

    /// Like `ThemeManager.GetString`: the key itself when missing.
    pub fn get<'a>(&self, key: &'a str) -> &'a str
    where
        'static: 'a,
    {
        self.try_get(key).unwrap_or(key)
    }
}

#[cfg(windows)]
fn system_ui_language() -> Option<String> {
    // CultureInfo.InstalledUICulture is the system default UI language.
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDefaultUILanguage() -> u16;
        fn LCIDToLocaleName(locale: u32, name: *mut u16, len: i32, flags: u32) -> i32;
    }
    let mut buffer = [0u16; 85];
    let len = unsafe {
        let lcid = GetSystemDefaultUILanguage() as u32;
        LCIDToLocaleName(lcid, buffer.as_mut_ptr(), buffer.len() as i32, 0)
    };
    (len > 1).then(|| String::from_utf16_lossy(&buffer[..len as usize - 1]))
}

#[cfg(not(windows))]
fn system_ui_language() -> Option<String> {
    let lang = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).ok()?;
    Some(lang.split('.').next()?.replace('_', "-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_strings_are_found_by_key() {
        let strings = Strings::new("en-US");

        assert_eq!(strings.get("menu.file"), "File");
    }

    #[test]
    fn missing_translation_falls_back_to_english() {
        let strings = Strings::new("ko-KR");

        assert_eq!(strings.get("menu.file"), "파일");
        assert_eq!(strings.get("tracks.selectsinger"), "가수 선택");
        assert_eq!(strings.get("no.such.key"), "no.such.key");
    }

    #[test]
    fn unregistered_language_uses_english() {
        let strings = Strings::new("ar-SA");

        assert_eq!(strings.language(), "en-US");
    }

    #[test]
    fn commented_out_entries_are_not_loaded() {
        let (_, korean) = table("ko-KR").unwrap();

        assert!(lookup(korean, "ui.fontfamily").is_none());
    }
}
