//! `VogenSinger`, `VogenSingerLoader` and `VogenSingerInstaller`: singers packed in `.vogeon` zips
//! holding `meta.json` and `model.onnx`.

use std::any::Any;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openutau_classic::singer_manager::SingerLoader;
use openutau_core::ustx::{Singer, SingerRef, TextEncoding, UOto, USingerType};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use serde::Deserialize;

pub const FILE_EXT: &str = ".vogeon";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VogenMeta {
    pub name: Option<String>,
    pub id: Option<String>,
    pub version: Option<String>,
    pub built_by: Option<String>,
    pub voice_by: Option<String>,
    pub avatar: Option<String>,
    pub portrait: Option<String>,
    pub portrait_opacity: f32,
    pub portrait_height: i32,
    pub web: Option<String>,
    pub misc: Option<String>,
}

impl Default for VogenMeta {
    fn default() -> Self {
        Self {
            name: None,
            id: None,
            version: None,
            built_by: None,
            voice_by: None,
            avatar: None,
            portrait: None,
            portrait_opacity: 0.67,
            portrait_height: 0,
            web: None,
            misc: None,
        }
    }
}

pub struct VogenSinger {
    file_path: PathBuf,
    meta: VogenMeta,
    pub model: Vec<u8>,
    avatar_data: Option<Arc<Vec<u8>>>,
}

fn text(value: &Option<String>) -> String {
    value.clone().unwrap_or_default()
}

type Archive = zip::ZipArchive<File>;

fn open_archive(path: &Path) -> anyhow::Result<Archive> {
    Ok(zip::ZipArchive::new(File::open(path)?)?)
}

/// `Zip.ExtractBytes`: `None` when the archive has no entry `key`.
fn extract_bytes(archive: &mut Archive, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let mut entry = match archive.by_name(key) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

impl VogenSinger {
    pub fn new(file_path: PathBuf, meta: VogenMeta, model: Vec<u8>, avatar: Option<Vec<u8>>) -> Self {
        Self { file_path, meta, model, avatar_data: avatar.map(Arc::new) }
    }

    /// `VogenSingerLoader.LoadSinger`.
    pub fn load(file_path: &Path) -> anyhow::Result<VogenSinger> {
        let mut archive = open_archive(file_path)?;
        let meta_json = extract_bytes(&mut archive, "meta.json")?.ok_or_else(|| anyhow::anyhow!("Sequence contains no matching element"))?;
        let meta: VogenMeta = serde_json::from_slice(&meta_json)?;
        let model = extract_bytes(&mut archive, "model.onnx")?.ok_or_else(|| anyhow::anyhow!("missing model.onnx"))?;
        let avatar = match meta.avatar.as_deref().filter(|a| !a.is_empty()) {
            Some(avatar) => extract_bytes(&mut archive, avatar)?,
            None => None,
        };
        Ok(VogenSinger::new(file_path.to_path_buf(), meta, model, avatar))
    }
}

impl Singer for VogenSinger {
    fn id(&self) -> String {
        text(&self.meta.id)
    }
    fn name(&self) -> String {
        text(&self.meta.name)
    }
    fn singer_type(&self) -> USingerType {
        USingerType::Vogen
    }
    fn base_path(&self) -> String {
        self.file_path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }
    fn author(&self) -> String {
        text(&self.meta.built_by)
    }
    fn voice(&self) -> String {
        text(&self.meta.voice_by)
    }
    fn location(&self) -> String {
        self.file_path.to_string_lossy().into_owned()
    }
    fn web(&self) -> String {
        text(&self.meta.web)
    }
    fn version(&self) -> String {
        text(&self.meta.version)
    }
    fn other_info(&self) -> String {
        text(&self.meta.misc)
    }
    fn avatar(&self) -> String {
        text(&self.meta.avatar)
    }
    fn avatar_data(&self) -> Option<Arc<Vec<u8>>> {
        self.avatar_data.clone()
    }
    fn portrait(&self) -> String {
        text(&self.meta.portrait)
    }
    fn portrait_opacity(&self) -> f32 {
        self.meta.portrait_opacity
    }
    fn portrait_height(&self) -> i32 {
        self.meta.portrait_height
    }
    fn default_phonemizer(&self) -> String {
        "OpenUtau.Core.Vogen.VogenMandarinPhonemizer".into()
    }
    fn text_file_encoding(&self) -> TextEncoding {
        TextEncoding::Utf8
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        true
    }
    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        Some(Arc::new(UOto::dummy(phoneme)))
    }
    fn load_portrait(&self) -> Option<Vec<u8>> {
        let portrait = self.meta.portrait.as_deref().filter(|p| !p.is_empty())?;
        match open_archive(&self.file_path).and_then(|mut archive| extract_bytes(&mut archive, portrait)) {
            Ok(bytes) => bytes,
            Err(e) => {
                log::error!("Failed to load portrait of {}: {e:#}", self.file_path.display());
                None
            }
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn has_vogeon_extension(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(&FILE_EXT[1..]))
}

fn collect_vogeon_files(dir: &Path, recursive: bool, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect_vogeon_files(&path, recursive, files);
            }
        } else if has_vogeon_extension(&path) {
            files.push(path);
        }
    }
}

/// `VogenSingerLoader.SearchAll`: the singers in `base_path`, its subfolders too with the
/// "load deep folder singer" preference.
pub fn search_all(base_path: &Path) -> Vec<SingerRef> {
    if !base_path.is_dir() {
        return Vec::new();
    }
    let mut files = Vec::new();
    collect_vogeon_files(base_path, preferences::get().load_deep_folder_singer, &mut files);
    files
        .iter()
        .filter_map(|file| match VogenSinger::load(file) {
            Ok(singer) => Some(Arc::new(singer) as SingerRef),
            Err(e) => {
                log::error!("Failed to load Vogen singer. {e:#}");
                None
            }
        })
        .collect()
}

pub struct VogenSingerLoader;

impl SingerLoader for VogenSingerLoader {
    fn find_all_singers(&self, singers_paths: &[PathBuf]) -> Vec<SingerRef> {
        singers_paths.iter().flat_map(|path| search_all(path)).collect()
    }
}

/// `VogenSingerInstaller.Install`: copies the file into the singer install folder. C# reports an
/// existing file through a notification; here it is the error. The caller refreshes the singers.
pub fn install(file_path: &Path) -> anyhow::Result<PathBuf> {
    let file_name = file_path.file_name().ok_or_else(|| anyhow::anyhow!("{} is not a file", file_path.display()))?;
    let dest_name = PathManager::inst().singers_install_path().join(file_name);
    anyhow::ensure!(!dest_name.exists(), "{} already exist!", dest_name.display());
    std::fs::copy(file_path, &dest_name)?;
    Ok(dest_name)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn write_vogeon(path: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn meta_json_reads_camel_case_fields_with_defaults() {
        let meta: VogenMeta = serde_json::from_str(r#"{"name":"Gloria","id":"gloria","builtBy":"x","voiceBy":"y"}"#).unwrap();

        assert_eq!(meta.name.as_deref(), Some("Gloria"));
        assert_eq!(meta.built_by.as_deref(), Some("x"));
        assert_eq!(meta.portrait_opacity, 0.67);
    }

    #[test]
    fn vogeon_loads_meta_model_and_avatar() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.vogeon");
        write_vogeon(&path, &[("meta.json", br#"{"name":"A","id":"a","avatar":"a.png"}"#), ("model.onnx", b"m"), ("a.png", b"png")]);

        let singer = VogenSinger::load(&path).unwrap();

        assert_eq!(singer.id(), "a");
        assert_eq!(singer.model, b"m");
        assert_eq!(singer.avatar_data().unwrap().as_slice(), b"png");
        assert_eq!(singer.location(), path.to_string_lossy());
    }

    #[test]
    fn vogeon_without_model_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.vogeon");
        write_vogeon(&path, &[("meta.json", br#"{"name":"A"}"#)]);

        assert_eq!(VogenSinger::load(&path).err().unwrap().to_string(), "missing model.onnx");
    }

    #[test]
    fn search_skips_broken_files_and_other_extensions() {
        let dir = tempfile::tempdir().unwrap();
        write_vogeon(&dir.path().join("good.vogeon"), &[("meta.json", br#"{"id":"g"}"#), ("model.onnx", b"m")]);
        std::fs::write(dir.path().join("bad.vogeon"), b"not a zip").unwrap();
        std::fs::write(dir.path().join("other.zip"), b"").unwrap();

        let singers = search_all(dir.path());

        assert_eq!(singers.iter().map(|s| s.id()).collect::<Vec<_>>(), vec!["g"]);
    }

    #[test]
    #[ignore = "needs a Vogen voicebank: set VOGEN_VOICEBANK to a .vogeon file"]
    fn installed_voicebank_loads() {
        let path = std::env::var("VOGEN_VOICEBANK").unwrap();

        let singer = VogenSinger::load(Path::new(&path)).unwrap();

        assert!(!singer.model.is_empty());
    }
}
