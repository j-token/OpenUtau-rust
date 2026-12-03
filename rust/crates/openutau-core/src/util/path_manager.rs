use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use unicode_segmentation::UnicodeSegmentation;

use crate::util::preferences;

/// Application folders, resolved once per process like the C# `PathManager.Inst`.
#[derive(Clone, Debug)]
pub struct PathManager {
    pub root_path: PathBuf,
    pub data_path: PathBuf,
    pub cache_path: PathBuf,
    pub home_path_is_ascii: bool,
    pub is_installed: bool,
    pub is_app_image: bool,
    pub app_image_path: Option<PathBuf>,
}

static INSTANCE: Lazy<PathManager> = Lazy::new(PathManager::detect);

const DATA_PATH_VARIABLE: &str = "OPENUTAU_DATA_PATH";

const CSHARP_PREFS_FILE: &str = "prefs.json";
const RUST_PREFS_FILE: &str = "prefs-rust.json";
const CSHARP_NOTE_PRESETS_FILE: &str = "notepresets.json";
const RUST_NOTE_PRESETS_FILE: &str = "notepresets-rust.json";

const SIZE_UNITS:[&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];

impl PathManager {
    pub fn inst() -> &'static PathManager {
        &INSTANCE
    }

    /// The platform folders of C#, unless `OPENUTAU_DATA_PATH` names another data folder
    /// (for tests and captures that must not touch the user's preferences).
    fn detect() -> PathManager {
        let paths = Self::detect_platform();
        match env_non_empty(DATA_PATH_VARIABLE) {
            Some(data_path) => paths.with_data_path(PathBuf::from(data_path)),
            None => paths,
        }
    }

    /// The cache moves along when it is the data folder's `Cache`, as on Windows.
    fn with_data_path(self, data_path: PathBuf) -> PathManager {
        let cache_path = if self.cache_path == self.data_path.join("Cache") { data_path.join("Cache") } else { self.cache_path };
        let home_path_is_ascii = self.home_path_is_ascii && is_ascii_text_elements(&data_path.to_string_lossy());
        PathManager { data_path, cache_path, home_path_is_ascii, ..self }
    }

    fn detect_platform() -> PathManager {
        let root_path = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let home = home_dir();
        if cfg!(target_os = "macos") {
            let data_path = home.join("Library").join("OpenUtau");
            let cache_path = home.join("Library").join("Caches").join("OpenUtau");
            let old_cache = data_path.join("Cache");
            if old_cache.is_dir() {
                let _ = std::fs::remove_dir_all(&old_cache);
            }
            return PathManager {
                root_path,
                data_path,
                cache_path,
                home_path_is_ascii: true,
                is_installed: false,
                is_app_image: false,
                app_image_path: None,
            };
        }
        if cfg!(target_os = "linux") {
            let data_home = env_non_empty("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local").join("share"));
            let cache_home = env_non_empty("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cache"));
            let app_image_path = std::env::var_os("APPIMAGE").map(PathBuf::from);
            let is_app_image = app_image_path.as_ref().is_some_and(|p| p.is_file())
                && std::env::var("IS_OPENUTAU_APPIMAGE").is_ok_and(|v| v == "true");
            return PathManager {
                root_path,
                data_path: data_home.join("OpenUtau"),
                cache_path: cache_home.join("OpenUtau"),
                home_path_is_ascii: true,
                is_installed: false,
                is_app_image,
                app_image_path,
            };
        }
        let app_dir = root_path.clone();
        let is_installed = app_dir.join("installed.txt").is_file();
        let documents_data_path = documents_dir(&home).join("OpenUtau");
        let data_path = choose_windows_data_path(is_installed, app_dir, documents_data_path);
        let home_path_is_ascii = is_ascii_text_elements(&data_path.to_string_lossy());
        PathManager {
            root_path,
            cache_path: data_path.join("Cache"),
            data_path,
            home_path_is_ascii,
            is_installed,
            is_app_image: false,
            app_image_path: None,
        }
    }

    pub fn singers_path_old(&self) -> PathBuf {
        self.data_path.join("Content").join("Singers")
    }
    pub fn singers_path(&self) -> PathBuf {
        self.data_path.join("Singers")
    }
    pub fn additional_singers_path(&self) -> String {
        preferences::get().additional_singer_path.clone()
    }
    pub fn singers_install_path(&self) -> PathBuf {
        let prefs = preferences::get();
        if prefs.install_to_additional_singers_path && !prefs.additional_singer_path.is_empty() {
            PathBuf::from(&prefs.additional_singer_path)
        } else {
            self.singers_path()
        }
    }
    pub fn resamplers_path(&self) -> PathBuf {
        self.data_path.join("Resamplers")
    }
    pub fn wavtools_path(&self) -> PathBuf {
        self.data_path.join("Wavtools")
    }
    pub fn dependency_path(&self) -> PathBuf {
        self.data_path.join("Dependencies")
    }
    pub fn plugins_path(&self) -> PathBuf {
        self.data_path.join("Plugins")
    }
    pub fn dictionaries_path(&self) -> PathBuf {
        self.data_path.join("Dictionaries")
    }
    pub fn templates_path(&self) -> PathBuf {
        self.data_path.join("Templates")
    }
    pub fn logs_path(&self) -> PathBuf {
        self.data_path.join("Logs")
    }
    pub fn log_file_path(&self) -> PathBuf {
        self.data_path.join("Logs").join("log.txt")
    }
    pub fn prefs_file_path(&self) -> PathBuf {
        self.data_path.join(RUST_PREFS_FILE)
    }
    pub fn themes_path(&self) -> PathBuf {
        self.data_path.join("Themes")
    }
    pub fn note_presets_file_path(&self) -> PathBuf {
        self.data_path.join(RUST_NOTE_PRESETS_FILE)
    }

    /// Copies the C# app's prefs.json and notepresets.json to this port's own files the first
    /// time, so that saving here never rewrites the C# app's settings.
    pub fn copy_csharp_settings(&self) {
        for (csharp_file, rust_file) in [(CSHARP_PREFS_FILE, RUST_PREFS_FILE), (CSHARP_NOTE_PRESETS_FILE, RUST_NOTE_PRESETS_FILE)] {
            let (from, to) = (self.data_path.join(csharp_file), self.data_path.join(rust_file));
            if to.exists() || !from.is_file() {
                continue;
            }
            match std::fs::copy(&from, &to) {
                Ok(_) => log::info!("Copied {} to {}.", from.display(), to.display()),
                Err(e) => log::error!("Failed to copy {} to {}: {e}", from.display(), to.display()),
            }
        }
    }
    pub fn backups_path(&self) -> PathBuf {
        self.data_path.join("Backups")
    }

    pub fn singers_paths(&self) -> Vec<PathBuf> {
        let mut list = vec![self.singers_path()];
        let old = self.singers_path_old();
        if old.is_dir() {
            list.push(old);
        }
        let additional = PathBuf::from(self.additional_singers_path());
        if !additional.as_os_str().is_empty() && additional.is_dir() {
            list.push(additional);
        }
        let mut distinct = Vec::with_capacity(list.len());
        for path in list {
            if !distinct.contains(&path) {
                distinct.push(path);
            }
        }
        distinct
    }

    /// `same_name_part_count` is how many voice parts in the project share `part_name`.
    pub fn get_part_save_path(&self, export_path: &Path, part_name: &str, part_no: usize, same_name_part_count: usize) -> PathBuf {
        let dir = export_path.parent().map(Path::to_path_buf).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        let file_name = file_stem(export_path);
        let mut name = replace_invalid_file_chars(part_name);
        if same_name_part_count > 1 {
            name.push_str(&format!("_{part_no:02}"));
        }
        dir.join(format!("{file_name}_{name}.ust"))
    }

    /// `same_name_track_count` is how many tracks in the project share `track_name`.
    pub fn get_export_path(&self, export_path: &Path, track_name: &str, track_no: i32, same_name_track_count: usize) -> PathBuf {
        let dir = export_path.parent().map(Path::to_path_buf).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        let file_name = file_stem(export_path);
        let mut name = replace_invalid_file_chars(track_name);
        if same_name_track_count > 1 {
            name.push_str(&format!("_{track_no:02}"));
        }
        dir.join(format!("{file_name}_{name}.wav"))
    }

    /// Deletes the cache contents. Stopping playback and dropping render state is the caller's job.
    pub fn clear_cache(&self) {
        let Ok(entries) = std::fs::read_dir(&self.cache_path) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let result = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            if let Err(e) = result {
                log::error!("Failed to delete {}: {e}", path.display());
            }
        }
    }

    pub fn get_cache_size(&self) -> String {
        if !self.cache_path.is_dir() {
            return "0B".into();
        }
        let mut size = dir_size(&self.cache_path) as f64;
        let mut order = 0;
        while size >= 1024.0 && order < SIZE_UNITS.len() - 1 {
            order += 1;
            size /= 1024.0;
        }
        format!("{}{}", format_up_to_two_decimals(size), SIZE_UNITS[order])
    }
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn home_dir() -> PathBuf {
    env_non_empty("HOME")
        .or_else(|| env_non_empty("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// A portable copy without settings of its own takes over the data folder of an installed
/// OpenUtau (C# or Rust), so settings, singers and resamplers carry over on the first run.
fn choose_windows_data_path(is_installed: bool, app_dir: PathBuf, documents_data_path: PathBuf) -> PathBuf {
    if is_installed {
        return documents_data_path;
    }
    let has_settings = |dir: &Path| dir.join(RUST_PREFS_FILE).is_file() || dir.join(CSHARP_PREFS_FILE).is_file();
    let has_own_prefs = has_settings(&app_dir);
    let has_installed_prefs = has_settings(&documents_data_path);
    if !has_own_prefs && has_installed_prefs {
        return documents_data_path;
    }
    app_dir
}

/// .NET `SpecialFolder.Personal`, which follows a Documents folder moved to OneDrive or another drive.
fn documents_dir(home: &Path) -> PathBuf {
    dirs::document_dir().unwrap_or_else(|| home.join("Documents"))
}

fn is_ascii_text_elements(text: &str) -> bool {
    text.graphemes(true).all(|g| {
        let mut chars = g.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if (c as u32) < 128)
    })
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Hand-written equivalent of the C# regex
/// `[\x00-\x1f<>:"/\\|?*]|^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9]|CLOCK\$)(\.|$)|[\.]$` (ignore case), replaced by `_`.
fn replace_invalid_file_chars(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    if let Some(len) = reserved_device_prefix_len(name) {
        out.push('_');
        rest = &name[len..];
    }
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        let is_last = chars.peek().is_none();
        let is_invalid = (c as u32) < 0x20 || "<>:\"/\\|?*".contains(c) || (c == '.' && is_last);
        out.push(if is_invalid { '_' } else { c });
    }
    out
}

fn reserved_device_prefix_len(name: &str) -> Option<usize> {
    let upper = name.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let device_len = if ["CON", "PRN", "AUX", "NUL"].iter().any(|d| upper.starts_with(d)) {
        3
    } else if (upper.starts_with("COM") || upper.starts_with("LPT")) && bytes.get(3).is_some_and(u8::is_ascii_digit) {
        4
    } else if upper.starts_with("CLOCK$") {
        6
    } else {
        return None;
    };
    match bytes.get(device_len) {
        None => Some(device_len),
        Some(b'.') => Some(device_len + 1),
        Some(_) => None,
    }
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => dir_size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

/// .NET custom format `0.##`.
fn format_up_to_two_decimals(value: f64) -> String {
    let text = format!("{:.2}", value);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(data_path: &str, cache_path: &str) -> PathManager {
        PathManager {
            root_path: PathBuf::from("app"),
            data_path: PathBuf::from(data_path),
            cache_path: PathBuf::from(cache_path),
            home_path_is_ascii: true,
            is_installed: false,
            is_app_image: false,
            app_image_path: None,
        }
    }

    #[test]
    fn another_data_folder_takes_prefs_and_the_cache_under_it_along() {
        let moved = paths("app", "app/Cache").with_data_path(PathBuf::from("test-data"));

        assert_eq!(moved.prefs_file_path(), Path::new("test-data/prefs-rust.json"));
        assert_eq!(moved.cache_path, Path::new("test-data/Cache"));
    }

    #[test]
    fn another_data_folder_leaves_a_separate_cache_folder() {
        let moved = paths("share/OpenUtau", "cache/OpenUtau").with_data_path(PathBuf::from("test-data"));

        assert_eq!(moved.cache_path, Path::new("cache/OpenUtau"));
    }

    struct TempDirs {
        root: PathBuf,
        app: PathBuf,
        documents_data: PathBuf,
    }

    impl TempDirs {
        fn new(name: &str) -> TempDirs {
            let root = std::env::temp_dir().join(format!("ou-paths-{name}-{}", std::process::id()));
            let app = root.join("app");
            let documents_data = root.join("Documents").join("OpenUtau");
            std::fs::create_dir_all(&app).unwrap();
            std::fs::create_dir_all(&documents_data).unwrap();
            TempDirs { root, app, documents_data }
        }
    }

    impl Drop for TempDirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn first_portable_run_uses_existing_openutau_data_in_documents() {
        let dirs = TempDirs::new("first-run");
        std::fs::write(dirs.documents_data.join("prefs.json"), "{}").unwrap();

        let chosen = choose_windows_data_path(false, dirs.app.clone(), dirs.documents_data.clone());

        assert_eq!(chosen, dirs.documents_data);
    }

    #[test]
    fn portable_copy_with_its_own_prefs_keeps_its_folder() {
        let dirs = TempDirs::new("own-prefs");
        std::fs::write(dirs.documents_data.join("prefs.json"), "{}").unwrap();
        std::fs::write(dirs.app.join("prefs.json"), "{}").unwrap();

        let chosen = choose_windows_data_path(false, dirs.app.clone(), dirs.documents_data.clone());

        assert_eq!(chosen, dirs.app);
    }

    #[test]
    fn portable_copy_without_existing_openutau_data_uses_its_folder() {
        let dirs = TempDirs::new("no-data");

        let chosen = choose_windows_data_path(false, dirs.app.clone(), dirs.documents_data.clone());

        assert_eq!(chosen, dirs.app);
    }

    #[test]
    fn csharp_settings_are_copied_once_and_left_unchanged() {
        let dirs = TempDirs::new("copy-settings");
        std::fs::write(dirs.documents_data.join("prefs.json"), r#"{"Beta":true}"#).unwrap();
        std::fs::write(dirs.documents_data.join("notepresets-rust.json"), "rust").unwrap();
        std::fs::write(dirs.documents_data.join("notepresets.json"), "csharp").unwrap();
        let data = paths("", "").with_data_path(dirs.documents_data.clone());

        data.copy_csharp_settings();

        assert_eq!(std::fs::read_to_string(data.prefs_file_path()).unwrap(), r#"{"Beta":true}"#);
        assert_eq!(std::fs::read_to_string(data.note_presets_file_path()).unwrap(), "rust");
        assert_eq!(std::fs::read_to_string(dirs.documents_data.join("prefs.json")).unwrap(), r#"{"Beta":true}"#);
    }

    #[test]
    fn invalid_file_characters_are_replaced() {
        assert_eq!(replace_invalid_file_chars("a/b:c"), "a_b_c");
        assert_eq!(replace_invalid_file_chars("CON"), "_");
        assert_eq!(replace_invalid_file_chars("con.txt"), "_txt");
        assert_eq!(replace_invalid_file_chars("CONSOLE"), "CONSOLE");
        assert_eq!(replace_invalid_file_chars("track."), "track_");
    }

    #[test]
    fn cache_size_uses_up_to_two_decimals() {
        assert_eq!(format_up_to_two_decimals(1.5), "1.5");
        assert_eq!(format_up_to_two_decimals(2.0), "2");
        assert_eq!(format_up_to_two_decimals(1.256), "1.26");
    }
}
