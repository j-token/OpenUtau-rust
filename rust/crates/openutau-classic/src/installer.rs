use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::Result;
use encoding_rs::Encoding;

use crate::text;
use crate::voicebank_config::VoicebankConfig;

const CHARACTER_TXT: &str = "character.txt";
const CHARACTER_YAML: &str = "character.yaml";
const INSTALL_TXT: &str = "install.txt";

pub type Progress = dyn Fn(f64, &str) + Send + Sync;

/// The entry time SharpCompress gives an extracted file: the archive keeps local time, which
/// `File.SetLastWriteTime` converts with the time zone rules of that date.
#[cfg(windows)]
fn local_time(time: zip::DateTime) -> Option<std::time::SystemTime> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
    const UNIX_EPOCH_IN_FILETIME_TICKS: u64 = 116_444_736_000_000_000;

    let local = SYSTEMTIME {
        wYear: time.year(),
        wMonth: time.month().into(),
        wDayOfWeek: 0,
        wDay: time.day().into(),
        wHour: time.hour().into(),
        wMinute: time.minute().into(),
        wSecond: time.second().into(),
        wMilliseconds: 0,
    };
    let mut utc = local;
    let mut file_time = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: the structures outlive the calls, and a null time zone means the current one.
    let converted = unsafe {
        TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) != 0 && SystemTimeToFileTime(&utc, &mut file_time) != 0
    };
    if !converted {
        return None;
    }
    let ticks = (u64::from(file_time.dwHighDateTime) << 32) | u64::from(file_time.dwLowDateTime);
    let since_unix_epoch = ticks.checked_sub(UNIX_EPOCH_IN_FILETIME_TICKS)?;
    Some(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(since_unix_epoch * 100))
}

#[cfg(not(windows))]
fn local_time(_: zip::DateTime) -> Option<std::time::SystemTime> {
    None
}

struct Entry {
    index: usize,
    key: String,
    is_directory: bool,
}

/// Installs a zipped voicebank. Entry names are decoded with `archive_encoding` (e.g. Shift-JIS),
/// and voicebanks without character.yaml get one naming `text_encoding` and the singer type.
pub struct VoicebankInstaller<'a> {
    base_path: PathBuf,
    progress: &'a Progress,
    archive_encoding: &'static Encoding,
    text_encoding: &'static Encoding,
}

impl<'a> VoicebankInstaller<'a> {
    pub fn new(base_path: impl Into<PathBuf>, progress: &'a Progress, archive_encoding: &'static Encoding, text_encoding: &'static Encoding) -> Result<Self> {
        let base_path = base_path.into();
        std::fs::create_dir_all(&base_path)?;
        Ok(VoicebankInstaller { base_path, progress, archive_encoding, text_encoding })
    }

    pub fn install(&mut self, path: &Path, singer_type: &str) -> Result<()> {
        (self.progress)(0.0, "Analyzing archive...");
        let mut archive = zip::ZipArchive::new(File::open(path)?)?;
        let mut entries = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            let file = archive.by_index_raw(index)?;
            let key = text::decode(file.name_raw(), self.archive_encoding);
            entries.push(Entry { index, is_directory: file.is_dir() || key.ends_with('/') || key.ends_with('\\'), key });
        }
        let mut touches = Vec::new();
        self.adjust_base_path(&entries, path, &mut touches);
        let total = entries.len();
        let has_character_yaml = entries.iter().any(|e| entry_file_name(&e.key) == CHARACTER_YAML);
        for (count, entry) in entries.iter().enumerate() {
            let fixed_key = entry.key.replace('\\', "/");
            (self.progress)(100.0 * (count + 1) as f64 / total as f64, &fixed_key);
            if !is_inside_base(&fixed_key) {
                continue;
            }
            let file_path = self.base_path.join(&fixed_key);
            std::fs::create_dir_all(text::dir_of(&file_path))?;
            if entry.is_directory || fixed_key == INSTALL_TXT {
                continue;
            }
            let mut file = archive.by_index(entry.index)?;
            let modified = file.last_modified().and_then(local_time);
            let mut out = File::create(&file_path)?;
            std::io::copy(&mut file, &mut out)?;
            if let Some(modified) = modified {
                out.set_modified(modified)?;
            }
            drop(out);
            let file_name = text::file_name(&file_path);
            if !has_character_yaml && file_name == CHARACTER_TXT {
                let config = VoicebankConfig {
                    text_file_encoding: Some(text::web_name(self.text_encoding)),
                    singer_type: Some(singer_type.to_string()),
                    ..Default::default()
                };
                config.save(Path::new(&file_path.to_string_lossy().replace(".txt", ".yaml")))?;
            }
            if has_character_yaml && file_name == CHARACTER_YAML {
                let mut config = VoicebankConfig::load(&file_path)?.unwrap_or_default();
                if config.singer_type.as_deref().unwrap_or("").is_empty() {
                    config.singer_type = Some(singer_type.to_string());
                    config.save(&file_path)?;
                }
            }
        }
        for touch in touches {
            if let Some(parent) = touch.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&touch, "\n")?;
            let config = VoicebankConfig { text_file_encoding: Some(text::web_name(self.text_encoding)), ..Default::default() };
            config.save(Path::new(&touch.to_string_lossy().replace(".txt", ".yaml")))?;
        }
        Ok(())
    }

    /// Archives with loose files are installed into a folder named after the archive; root folders
    /// without character.txt get an empty one so they are found as voicebanks.
    fn adjust_base_path(&mut self, entries: &[Entry], archive_path: &Path, touches: &mut Vec<PathBuf>) {
        let dirs_and_files: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        let is_root_level = |key: &str, sep: char| key.find(sep).map_or(true, |i| i == key.len() - 1);
        let root_dirs: Vec<&Entry> =
            entries.iter().filter(|e| e.is_directory && is_root_level(&e.key, '\\') && is_root_level(&e.key, '/')).collect();
        let root_files: Vec<&Entry> = entries
            .iter()
            .filter(|e| !e.is_directory && !e.key.contains(['\\', '/']) && e.key != INSTALL_TXT)
            .collect();
        if !root_files.is_empty() {
            self.base_path = self.base_path.join(text::file_stem(archive_path).trim());
            if !root_files.iter().any(|e| e.key == CHARACTER_TXT) {
                touches.push(self.base_path.join(CHARACTER_TXT));
            }
            return;
        }
        for dir in root_dirs.into_iter().filter(|dir| is_inside_base(&dir.key.replace('\\', "/"))) {
            let key = &dir.key;
            let has_character_txt = [format!("{key}{CHARACTER_TXT}"), format!("{key}\\{CHARACTER_TXT}"), format!("{key}/{CHARACTER_TXT}")]
                .iter()
                .any(|k| dirs_and_files.contains(k.as_str()));
            if !has_character_txt {
                touches.push(self.base_path.join(key).join(CHARACTER_TXT));
            }
        }
    }
}

/// Prevents zip slip: `..`, a root, or a drive prefix would take the joined path out of the base
/// path. A drive-relative name such as `C:evil.dll` has no root but replaces the base path when
/// joined, so every part must be a plain name.
fn is_inside_base(key: &str) -> bool {
    !key.contains("..") && Path::new(key).components().all(|part| matches!(part, std::path::Component::Normal(_)))
}

fn entry_file_name(key: &str) -> &str {
    key.rsplit(['/', '\\']).next().unwrap_or(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stored (uncompressed) zip whose entry names are raw bytes without the UTF-8 flag,
    /// as old Japanese archivers write them.
    fn stored_zip(entries: &[(Vec<u8>, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, content) in entries {
            let offset = out.len() as u32;
            let crc = crc32fast::hash(content);
            let mut fields = Vec::new();
            fields.extend_from_slice(&20u16.to_le_bytes());
            fields.extend_from_slice(&0u16.to_le_bytes());
            fields.extend_from_slice(&0u16.to_le_bytes());
            fields.extend_from_slice(&0u32.to_le_bytes());
            fields.extend_from_slice(&crc.to_le_bytes());
            fields.extend_from_slice(&(content.len() as u32).to_le_bytes());
            fields.extend_from_slice(&(content.len() as u32).to_le_bytes());
            fields.extend_from_slice(&(name.len() as u16).to_le_bytes());
            fields.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0x04034b50u32.to_le_bytes());
            out.extend_from_slice(&fields);
            out.extend_from_slice(name);
            out.extend_from_slice(content);
            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&fields);
            central.extend_from_slice(&[0u8; 6]);
            let external_attributes: u32 = if name.ends_with(b"/") { 0x10 } else { 0 };
            central.extend_from_slice(&external_attributes.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let central_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn sjis(s: &str) -> Vec<u8> {
        encoding_rs::SHIFT_JIS.encode(s).0.into_owned()
    }

    #[test]
    fn shift_jis_names_and_missing_yaml_are_handled() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("bank.zip");
        let zip_bytes = stored_zip(&[
            (sjis("歌手/"), b""),
            (sjis("歌手/character.txt"), b"name=test"),
            (sjis("歌手/あ.wav"), b"RIFF"),
        ]);
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let singers = dir.path().join("Singers");
        let progress = |_: f64, _: &str| {};

        let mut installer = VoicebankInstaller::new(&singers, &progress, encoding_rs::SHIFT_JIS, encoding_rs::SHIFT_JIS).unwrap();
        installer.install(&zip_path, "utau").unwrap();

        assert!(singers.join("歌手").join("あ.wav").is_file());
        let config = VoicebankConfig::load(&singers.join("歌手").join(CHARACTER_YAML)).unwrap().unwrap();
        assert_eq!(config.text_file_encoding.as_deref(), Some("shift_jis"));
        assert_eq!(config.singer_type.as_deref(), Some("utau"));
    }

    #[test]
    fn names_that_would_leave_the_singers_folder_are_refused() {
        let refused = ["../evil.dll", "/evil.dll", "C:evil.dll", "C:/evil.dll", "bank/../../evil.dll"];

        let accepted = refused.iter().filter(|key| is_inside_base(key)).count();

        assert_eq!(accepted, 0);
        assert!(is_inside_base("bank/あ.wav"));
    }

    #[test]
    fn loose_files_go_into_a_folder_named_after_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("loose bank.zip");
        std::fs::write(&zip_path, stored_zip(&[(b"oto.ini".to_vec(), b"a.wav=a,0,0,0,0,0")])).unwrap();
        let singers = dir.path().join("Singers");
        let progress = |_: f64, _: &str| {};

        let mut installer = VoicebankInstaller::new(&singers, &progress, encoding_rs::SHIFT_JIS, encoding_rs::UTF_8).unwrap();
        installer.install(&zip_path, "utau").unwrap();

        let bank = singers.join("loose bank");
        assert!(bank.join("oto.ini").is_file());
        assert_eq!(std::fs::read_to_string(bank.join(CHARACTER_TXT)).unwrap(), "\n");
        let config = VoicebankConfig::load(&bank.join(CHARACTER_YAML)).unwrap().unwrap();
        assert_eq!(config.text_file_encoding.as_deref(), Some("utf-8"));
    }
}
