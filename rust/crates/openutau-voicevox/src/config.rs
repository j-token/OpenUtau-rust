//! `VoicevoxConfig`: a singer's styles and assets, read from the engine.

use std::path::{Path, PathBuf};

use base64::Engine;
use openutau_classic::VoicebankConfig;
use openutau_core::ustx::USingerType;
use serde::Deserialize;

use crate::client::{VoicevoxClient, VoicevoxError, VoicevoxUrl};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SupportedFeatures {
    pub permitted_synthesis_morphing: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Styles {
    pub name: String,
    pub id: i32,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StyleInfos {
    pub id: i32,
    pub icon: String,
    pub portrait: String,
    pub voice_samples: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoicevoxConfig {
    pub supported_features: Option<SupportedFeatures>,
    pub name: String,
    pub speaker_uuid: String,
    pub styles: Vec<Styles>,
    pub version: String,
    pub policy: String,
    pub portrait_path: String,
    pub style_infos: Option<Vec<StyleInfos>>,
    /// For a future teacher singer; the engine never fills it.
    pub base_singer_style: Option<Vec<(String, Styles)>>,
    pub base_singer_name: String,
    pub base_singer_style_name: String,
}

/// An element of `/singers`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawVoicevoxConfig {
    supported_features: Option<SupportedFeatures>,
    name: String,
    speaker_uuid: String,
    styles: Vec<Styles>,
    version: String,
    base_singer_name: Option<String>,
    base_singer_style_name: Option<String>,
}

impl RawVoicevoxConfig {
    fn convert(self) -> VoicevoxConfig {
        VoicevoxConfig {
            name: self.name.replace('/', "_"),
            version: self.version,
            speaker_uuid: self.speaker_uuid,
            styles: self.styles,
            supported_features: self.supported_features,
            base_singer_name: self.base_singer_name.unwrap_or_default(),
            base_singer_style_name: self.base_singer_style_name.unwrap_or_default(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DependencyLicenses {
    name: Option<String>,
    version: Option<String>,
    license: Option<String>,
    text: Option<String>,
}

/// The parts of `/engine_manifest` OpenUtau keeps.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EngineManifest {
    manifest_version: Option<String>,
    terms_of_service: Option<String>,
    dependency_licenses: Option<Vec<DependencyLicenses>>,
}

const VERSION_FILE_NAME: &str = "manifest_version.txt";

#[cfg(windows)]
fn is_invalid_file_name_char(c: char) -> bool {
    matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/') || (c as u32) < 32
}

#[cfg(not(windows))]
fn is_invalid_file_name_char(c: char) -> bool {
    matches!(c, '\0' | '/')
}

impl EngineManifest {
    /// Writes the engine's licenses next to the singer folders, once per manifest version.
    fn save_licenses(&self, location: &Path) -> anyhow::Result<()> {
        let parent = location.parent().ok_or_else(|| anyhow::anyhow!("{} has no parent", location.display()))?;
        let license_directory = parent.join("Licenses");
        std::fs::create_dir_all(&license_directory)?;

        let version_file_path = license_directory.join(VERSION_FILE_NAME);
        let saved_version = if version_file_path.is_file() { std::fs::read_to_string(&version_file_path)?.trim().to_string() } else { String::new() };
        if Some(saved_version.as_str()) == self.manifest_version.as_deref() {
            return Ok(());
        }

        for entry in std::fs::read_dir(&license_directory)?.flatten() {
            let path = entry.path();
            if !path.is_file() || entry.file_name().to_string_lossy().eq_ignore_ascii_case(VERSION_FILE_NAME) {
                continue;
            }
            if let Err(e) = std::fs::remove_file(&path) {
                log::warn!("Could not delete {}: {e}", path.display());
            }
        }

        if let Some(terms) = self.terms_of_service.as_deref().filter(|t| !t.is_empty()) {
            std::fs::write(license_directory.join("terms_of_service.txt"), terms)?;
        }
        for item in self.dependency_licenses.iter().flatten() {
            let (Some(name), Some(text)) = (item.name.as_deref().filter(|n| !n.is_empty()), item.text.as_deref().filter(|t| !t.is_empty())) else {
                continue;
            };
            let file_name: String = name.replace('"', "").chars().map(|c| if is_invalid_file_name_char(c) { '_' } else { c }).collect();
            let content = format!(
                "license:{}\nversion:{}\n\n{text}",
                item.license.as_deref().unwrap_or(""),
                item.version.as_deref().unwrap_or("")
            );
            std::fs::write(license_directory.join(format!("{file_name}_License.txt")), content)?;
        }

        if let Some(version) = self.manifest_version.as_deref().filter(|v| !v.is_empty()) {
            std::fs::write(&version_file_path, version)?;
        }
        Ok(())
    }
}

fn get_json(url: VoicevoxUrl) -> anyhow::Result<serde_json::Value> {
    let (text, _) = VoicevoxClient::inst().send_request(&url)?;
    let value: serde_json::Value = serde_json::from_str(&text)?;
    if value.as_object().is_some_and(|o| o.contains_key("detail")) {
        let message = format!("Response was incorrect. : {value}");
        log::error!("{message}");
        return Err(VoicevoxError::new(message).into());
    }
    Ok(value)
}

impl VoicevoxConfig {
    /// `VoicevoxConfig.Load`: saves the engine licenses, writes a voicebank folder for every engine
    /// singer whose folder is missing or whose version changed, and returns the config of the
    /// singer named `name`.
    pub fn load(location: &Path, name: &str, version: &str) -> Result<VoicevoxConfig, VoicevoxError> {
        let manifest = get_json(VoicevoxUrl::new("GET", "/engine_manifest")).and_then(|value| Ok(serde_json::from_value::<EngineManifest>(value)?));
        match manifest {
            Ok(manifest) => {
                // Licenses are not needed to sing; the version file stays old, so saving is retried next time.
                if let Err(e) = manifest.save_licenses(location) {
                    log::error!("Could not save Licenses. {e:#}");
                }
            }
            Err(e) => {
                let message = format!("Could not load engine manifest.:{e:#}");
                log::error!("{message}");
                return Err(VoicevoxError::with_source(message, e));
            }
        }
        Self::load_singers(location, name, version).map_err(|e| {
            log::error!("Could not load VOICEVOX singer.");
            VoicevoxError::with_source("Could not load VOICEVOX singer.", e)
        })
    }

    fn load_singers(location: &Path, name: &str, version: &str) -> anyhow::Result<VoicevoxConfig> {
        let value = get_json(VoicevoxUrl::new("GET", "/singers"))?;
        let raw_configs: Vec<RawVoicevoxConfig> = serde_json::from_value(value.get("json").cloned().unwrap_or_default())?;
        let parent = location.parent().ok_or_else(|| anyhow::anyhow!("{} has no parent", location.display()))?;
        let mut configs = Vec::new();
        for raw in raw_configs {
            let config = raw.convert();
            let folder_path = parent.join(&config.name);
            let file_path = folder_path.join("character.yaml");
            if !file_path.is_file() || version != config.version {
                std::fs::create_dir_all(&folder_path)?;
                config.character_yaml().save(&file_path)?;
                std::fs::write(folder_path.join("character.txt"), "")?;
            }
            configs.push(config);
        }
        configs.into_iter().find(|c| c.name == name).ok_or_else(|| anyhow::anyhow!("Index was out of range."))
    }

    fn character_yaml(&self) -> VoicebankConfig {
        let image = match self.styles.first() {
            Some(style) => format!("{}_{}_icon.png", self.name, style.name),
            None => format!("{}_icon.png", self.name),
        };
        VoicebankConfig {
            name: Some(self.name.clone()),
            text_file_encoding: Some("utf-8".into()),
            singer_type: Some(USingerType::Voicevox.name().into()),
            portrait_height: 600,
            portrait: Some(format!("{}_portrait.png", self.name)),
            image: Some(image),
            version: Some(self.version.clone()),
            ..Default::default()
        }
    }

    /// `LoadInfo`: fetches the policy, portrait and style assets once.
    pub fn load_info(&mut self, location: &Path) -> anyhow::Result<()> {
        if self.style_infos.is_some() {
            return Ok(());
        }
        let url = VoicevoxUrl::new("GET", "/singer_info").query("speaker_uuid", self.speaker_uuid.clone());
        let (text, _) = VoicevoxClient::inst().send_request(&url)?;
        let value: serde_json::Value = serde_json::from_str(&text)?;
        if value.as_object().is_some_and(|o| o.contains_key("detail")) {
            log::error!("Response was incorrect. : {value}");
            return Ok(());
        }
        let info: RawSingerInfo = serde_json::from_value(value)?;
        info.set_info(self, location);
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawSingerInfo {
    policy: String,
    portrait: String,
    style_infos: Option<Vec<StyleInfos>>,
}

fn base64_to_file(base64: &str, path: &Path) {
    let written = base64::engine::general_purpose::STANDARD
        .decode(base64)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| Ok(std::fs::write(path, bytes)?));
    if let Err(e) = written {
        log::error!("{e:#}");
    }
}

fn base64_to_file_if_any(base64: &str, path: &Path) {
    if !base64.is_empty() {
        base64_to_file(base64, path);
    }
}

fn path_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

impl RawSingerInfo {
    fn set_info(&self, config: &mut VoicevoxConfig, location: &Path) {
        log::info!("Begin setup of Voicevox SingerInfo.");
        if let Err(e) = self.write_files(config, location) {
            log::error!("Could not create character file. : {e:#}");
        }
        log::info!("Voicevox SingerInfo setup complete.");
    }

    fn write_files(&self, config: &mut VoicevoxConfig, location: &Path) -> anyhow::Result<()> {
        if !self.policy.is_empty() {
            config.policy = self.policy.clone();
            std::fs::write(location.join("readme.txt"), &self.policy)?;
        }
        config.portrait_path = path_string(location.join(format!("{}_portrait.png", config.name)));
        base64_to_file(&self.portrait, Path::new(&config.portrait_path));
        let Some(raw_infos) = &self.style_infos else {
            return Ok(());
        };
        let infos = config.style_infos.insert(Vec::new());
        for (i, raw) in raw_infos.iter().enumerate() {
            infos.push(StyleInfos::default());
            let style_name = &config.styles.get(i).ok_or_else(|| anyhow::anyhow!("Index was out of range."))?.name;
            let prefix = format!("{}_{style_name}", config.name);
            for (a, sample) in raw.voice_samples.iter().enumerate() {
                let path = location.join(format!("{prefix}_{a}.wav"));
                base64_to_file_if_any(sample, &path);
                infos[i].voice_samples.push(path_string(path));
            }
            let icon = location.join(format!("{prefix}_icon.png"));
            base64_to_file_if_any(&raw.icon, &icon);
            infos[i].icon = path_string(icon);
            let portrait = location.join(format!("{prefix}_portrait.png"));
            base64_to_file_if_any(&self.portrait, &portrait);
            infos[i].portrait = path_string(portrait);
            infos[i].id = raw.id;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singers_response_converts_names_and_reads_styles() {
        let json = r#"[{"name":"A/B","speaker_uuid":"u","styles":[{"name":"ノーマル","id":3000,"type":"frame_decode"}],"version":"0.1.0","supported_features":{"permitted_synthesis_morphing":"ALL"}}]"#;

        let configs: Vec<RawVoicevoxConfig> = serde_json::from_str(json).unwrap();
        let config = configs.into_iter().next().unwrap().convert();

        assert_eq!(config.name, "A_B");
        assert_eq!(config.styles, vec![Styles { name: "ノーマル".into(), id: 3000, kind: "frame_decode".into() }]);
        assert_eq!(config.supported_features.unwrap().permitted_synthesis_morphing.as_deref(), Some("ALL"));
        assert!(config.style_infos.is_none());
    }

    #[test]
    fn character_yaml_names_the_first_style_icon() {
        let config = VoicevoxConfig {
            name: "四国めたん".into(),
            version: "1.0".into(),
            styles: vec![Styles { name: "あまあま".into(), id: 0, kind: "sing".into() }],
            ..Default::default()
        };

        let yaml = config.character_yaml();

        assert_eq!(yaml.image.as_deref(), Some("四国めたん_あまあま_icon.png"));
        assert_eq!(yaml.portrait.as_deref(), Some("四国めたん_portrait.png"));
        assert_eq!(yaml.singer_type.as_deref(), Some("voicevox"));
        assert_eq!(yaml.portrait_height, 600);
    }

    #[test]
    fn licenses_are_saved_once_per_manifest_version() {
        let dir = tempfile::tempdir().unwrap();
        let location = dir.path().join("singer");
        let manifest = EngineManifest {
            manifest_version: Some("0.13.1".into()),
            terms_of_service: Some("tos".into()),
            dependency_licenses: Some(vec![DependencyLicenses {
                name: Some("Open \"JTalk\"/x".into()),
                version: None,
                license: Some("BSD".into()),
                text: Some("text".into()),
            }]),
        };

        manifest.save_licenses(&location).unwrap();

        let licenses = dir.path().join("Licenses");
        assert_eq!(std::fs::read_to_string(licenses.join("manifest_version.txt")).unwrap(), "0.13.1");
        assert_eq!(std::fs::read_to_string(licenses.join("Open JTalk_x_License.txt")).unwrap(), "license:BSD\nversion:\n\ntext");
        std::fs::remove_file(licenses.join("terms_of_service.txt")).unwrap();
        manifest.save_licenses(&location).unwrap();
        assert!(!licenses.join("terms_of_service.txt").exists());
    }

    #[test]
    fn singer_info_writes_assets_per_style() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = VoicevoxConfig {
            name: "s".into(),
            styles: vec![Styles { name: "n".into(), id: 1, kind: "frame_decode".into() }],
            ..Default::default()
        };
        let info: RawSingerInfo =
            serde_json::from_str(r#"{"policy":"p","portrait":"AQI=","style_infos":[{"id":7,"icon":"Aw==","voice_samples":["BA=="]}]}"#).unwrap();

        info.set_info(&mut config, dir.path());

        let infos = config.style_infos.unwrap();
        assert_eq!(infos[0].id, 7);
        assert_eq!(std::fs::read(&infos[0].icon).unwrap(), vec![3]);
        assert_eq!(std::fs::read(&infos[0].voice_samples[0]).unwrap(), vec![4]);
        assert_eq!(std::fs::read(&infos[0].portrait).unwrap(), vec![1, 2]);
        assert_eq!(std::fs::read_to_string(dir.path().join("readme.txt")).unwrap(), "p");
    }
}
