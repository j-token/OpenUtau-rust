//! `DiffSingerSinger.cs`: a DiffSinger voicebank and its lazily loaded models.

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Context};
use indexmap::IndexMap;
use openutau_classic::text;
use openutau_classic::Voicebank;
use openutau_core::ustx::{Singer, SingerRef, TextEncoding, UOto, USingerType, USubbank};
use openutau_core::util::path_manager::PathManager;
use openutau_ml::onnx::{self, OnnxRunnerChoice};
use openutau_ml::package;
use openutau_render::classic::R2_VOCODER_PACKAGE_ID;
use parking_lot::Mutex;
use xxhash_rust::xxh64::xxh64;

use crate::config::DsConfig;
use crate::pitch::DsPitch;
use crate::speaker::SpeakerEmbedManager;
use crate::tensor::OnnxModel;
use crate::utils;
use crate::variance::DsVariance;
use crate::vocoder::DsVocoder;

#[derive(Default)]
struct Models {
    acoustic: Option<(Arc<OnnxModel>, u64)>,
    vocoder: Option<Arc<DsVocoder>>,
    pitch: Option<Arc<DsPitch>>,
    variance: Option<Arc<DsVariance>>,
    speaker_embed_manager: Option<Arc<SpeakerEmbedManager>>,
}

pub struct DiffSingerSinger {
    voicebank: Voicebank,
    location: PathBuf,
    errors: Vec<String>,
    avatar_data: Option<Arc<Vec<u8>>>,
    subbanks: Vec<Arc<USubbank>>,
    otos: Vec<Arc<UOto>>,
    pub phonemes: Vec<String>,
    phoneme_tokens: IndexMap<String, i64>,
    pub language_ids: HashMap<String, i64>,
    pub ds_config: DsConfig,
    /// Building, handing out and freeing the models are mutually exclusive. A model in use stays
    /// alive through its `Arc` when `free_memory` drops the singer's reference.
    models: Mutex<Models>,
}

impl DiffSingerSinger {
    pub fn new(voicebank: Voicebank) -> DiffSingerSinger {
        let location = voicebank.dir();
        let mut errors = Vec::new();
        let avatar_data = voicebank.image.as_ref().map(|image| location.join(image)).filter(|path| path.is_file()).and_then(|path| {
            std::fs::read(&path).map(Arc::new).map_err(|e| log::error!("Failed to load avatar data. {e}")).ok()
        });
        if avatar_data.is_none() {
            log::info!("Avatar not found");
        }
        let subbanks =
            voicebank.subbanks.iter().map(|s| Arc::new(USubbank::new(&s.color, &s.prefix, &s.suffix, s.tone_ranges.as_deref().unwrap_or(&[])))).collect();

        let config_path = location.join("dsconfig.yaml");
        let mut ds_config = DsConfig::default();
        let mut loaded_config = false;
        if config_path.is_file() {
            match utils::read_utf8(&config_path).and_then(|text| DsConfig::parse(&text)) {
                Ok(config) => {
                    ds_config = config;
                    loaded_config = true;
                }
                Err(e) => {
                    log::error!("Failed to load dsconfig.yaml for {} from {}: {e:#}", voicebank.name, config_path.display());
                    errors.push(format!("Failed to load dsconfig.yaml: {e}"));
                }
            }
        } else {
            log::error!("dsconfig.yaml not found for {} at {}", voicebank.name, config_path.display());
            errors.push(format!("dsconfig.yaml not found at {}", config_path.display()));
        }

        let mut phoneme_tokens = IndexMap::new();
        let mut language_ids = HashMap::new();
        if loaded_config {
            let phonemes_path = location.join(ds_config.phonemes.as_deref().unwrap_or_default());
            if phonemes_path.is_file() {
                match utils::load_phonemes(&phonemes_path) {
                    Ok(tokens) => phoneme_tokens = tokens,
                    Err(e) => {
                        log::error!("Failed to load phoneme tokens for {} from {}: {e:#}", voicebank.name, phonemes_path.display());
                        errors.push(format!("Failed to load phoneme tokens: {e}"));
                    }
                }
            } else {
                log::error!("phonemes file not found for {} at {}", voicebank.name, phonemes_path.display());
                errors.push(format!("Phonemes file not found at {}", phonemes_path.display()));
            }
            if ds_config.use_lang_id {
                match &ds_config.languages {
                    None => {
                        log::error!("\"languages\" field is not specified in dsconfig.yaml");
                        errors.push("\"languages\" field is not specified in dsconfig.yaml but use_lang_id is true".into());
                    }
                    Some(languages) => {
                        let path = location.join(languages);
                        match utils::load_language_ids(&path) {
                            Ok(ids) => language_ids = ids,
                            Err(e) => {
                                log::error!("failed to load language id from {}: {e:#}", path.display());
                                errors.push(format!("Failed to load language IDs: {e}"));
                            }
                        }
                    }
                }
            }
        }
        let phonemes: Vec<String> = phoneme_tokens.keys().cloned().collect();
        let otos = phonemes.iter().map(|phoneme| Arc::new(UOto::dummy(phoneme))).collect();

        DiffSingerSinger {
            voicebank,
            location,
            errors,
            avatar_data,
            subbanks,
            otos,
            phonemes,
            phoneme_tokens,
            language_ids,
            ds_config,
            models: Mutex::new(Models::default()),
        }
    }

    pub fn create(voicebank: Voicebank) -> SingerRef {
        Arc::new(DiffSingerSinger::new(voicebank))
    }

    pub fn location_path(&self) -> &Path {
        &self.location
    }

    pub fn has_pitch_predictor(&self) -> bool {
        self.location.join("dspitch").join("dsconfig.yaml").is_file()
    }

    pub fn has_variance_predictor(&self) -> bool {
        self.location.join("dsvariance").join("dsconfig.yaml").is_file()
    }

    pub fn subbank_list(&self) -> &[Arc<USubbank>] {
        &self.subbanks
    }

    pub fn error_list(&self) -> &[String] {
        &self.errors
    }

    /// The acoustic model and the hash of its file.
    pub fn acoustic_model(&self) -> anyhow::Result<(Arc<OnnxModel>, u64)> {
        let _dml_scope = onnx::enter_dml_scope();
        let mut models = self.models.lock();
        if let Some(acoustic) = &models.acoustic {
            return Ok(acoustic.clone());
        }
        let path = self.location.join(self.ds_config.acoustic.as_deref().unwrap_or_default());
        let bytes = std::fs::read(&path).with_context(|| format!("Could not find file '{}'.", path.display()))?;
        let hash = xxh64(&bytes, 0);
        let acoustic = (Arc::new(OnnxModel::from_memory(&bytes, OnnxRunnerChoice::Default)?), hash);
        models.acoustic = Some(acoustic.clone());
        Ok(acoustic)
    }

    /// The voicebank's own `dsvocoder`, else the dependency it names, else the universal
    /// pc-nsf-hifigan so older voicebanks naming an early vocoder still render.
    pub fn vocoder(&self) -> anyhow::Result<Arc<DsVocoder>> {
        let _dml_scope = onnx::enter_dml_scope();
        let mut models = self.models.lock();
        if let Some(vocoder) = &models.vocoder {
            return Ok(vocoder.clone());
        }
        let dependency_path = PathManager::inst().dependency_path();
        let bundled = self.location.join("dsvocoder");
        let location = match self.ds_config.vocoder.as_deref() {
            _ if bundled.join("vocoder.yaml").is_file() => bundled,
            Some(named) if !named.is_empty() => {
                let named_path = dependency_path.join(named);
                let universal_path = dependency_path.join(R2_VOCODER_PACKAGE_ID);
                if named_path.join("vocoder.yaml").is_file() {
                    named_path
                } else if universal_path.join("vocoder.yaml").is_file() {
                    universal_path
                } else {
                    return Err(package::missing_package(&[R2_VOCODER_PACKAGE_ID]));
                }
            }
            // No vocoder declared: loading the dependency folder fails with the "download a
            // vocoder" hint.
            other => dependency_path.join(other.unwrap_or_default()),
        };
        let vocoder = Arc::new(DsVocoder::new(&location)?);
        models.vocoder = Some(vocoder.clone());
        Ok(vocoder)
    }

    pub fn pitch_predictor(&self) -> anyhow::Result<Option<Arc<DsPitch>>> {
        let _dml_scope = onnx::enter_dml_scope();
        let mut models = self.models.lock();
        if models.pitch.is_none() && self.has_pitch_predictor() {
            models.pitch = Some(Arc::new(DsPitch::new(&self.location.join("dspitch"))?));
        }
        Ok(models.pitch.clone())
    }

    pub fn variance_predictor(&self) -> anyhow::Result<Option<Arc<DsVariance>>> {
        let _dml_scope = onnx::enter_dml_scope();
        let mut models = self.models.lock();
        if models.variance.is_none() && self.has_variance_predictor() {
            models.variance = Some(Arc::new(DsVariance::new(&self.location.join("dsvariance"))?));
        }
        Ok(models.variance.clone())
    }

    pub fn speaker_embed_manager(&self) -> Arc<SpeakerEmbedManager> {
        let mut models = self.models.lock();
        models.speaker_embed_manager.get_or_insert_with(|| Arc::new(SpeakerEmbedManager::new(&self.ds_config, &self.location))).clone()
    }

    pub fn phoneme_tokenize(&self, phoneme: &str) -> anyhow::Result<i64> {
        if self.phoneme_tokens.is_empty() {
            return Err(anyhow!(
                "Phoneme vocabulary is not loaded for singer \"{}\". Please check that dsconfig.yaml and the phonemes file are valid.",
                self.voicebank.name
            ));
        }
        self.phoneme_tokens.get(phoneme).copied().ok_or_else(|| {
            let phonemes = self.location.join(self.ds_config.phonemes.as_deref().unwrap_or_default());
            anyhow!("Phoneme \"{phoneme}\" isn't supported by acoustic model. Please check {}", phonemes.display())
        })
    }

    fn resolve(&self, file: &Option<String>) -> String {
        file.as_ref().map(|f| self.location.join(f).to_string_lossy().into_owned()).unwrap_or_default()
    }
}

impl Singer for DiffSingerSinger {
    fn id(&self) -> String {
        self.voicebank.id.clone()
    }
    fn name(&self) -> String {
        self.voicebank.name.clone()
    }
    fn localized_names(&self) -> Option<HashMap<String, String>> {
        (!self.voicebank.localized_names.is_empty()).then(|| self.voicebank.localized_names.clone())
    }
    fn search_terms(&self) -> Vec<String> {
        self.voicebank.search_terms.clone()
    }
    fn singer_type(&self) -> USingerType {
        self.voicebank.singer_type
    }
    fn base_path(&self) -> String {
        self.voicebank.base_path.to_string_lossy().into_owned()
    }
    fn author(&self) -> String {
        self.voicebank.author.clone()
    }
    fn voice(&self) -> String {
        self.voicebank.voice.clone()
    }
    fn location(&self) -> String {
        self.location.to_string_lossy().into_owned()
    }
    fn web(&self) -> String {
        self.voicebank.web.clone()
    }
    fn version(&self) -> String {
        self.voicebank.version.clone()
    }
    fn other_info(&self) -> String {
        self.voicebank.other_info.clone()
    }
    fn errors(&self) -> Vec<String> {
        self.errors.clone()
    }
    fn avatar(&self) -> String {
        self.resolve(&self.voicebank.image)
    }
    fn avatar_data(&self) -> Option<Arc<Vec<u8>>> {
        self.avatar_data.clone()
    }
    fn portrait(&self) -> String {
        self.resolve(&self.voicebank.portrait)
    }
    fn portrait_opacity(&self) -> f32 {
        self.voicebank.portrait_opacity
    }
    fn portrait_height(&self) -> i32 {
        self.voicebank.portrait_height
    }
    fn sample(&self) -> String {
        self.resolve(&self.voicebank.sample)
    }
    fn default_phonemizer(&self) -> String {
        self.voicebank.default_phonemizer.clone()
    }
    fn text_file_encoding(&self) -> TextEncoding {
        text::to_text_encoding(self.voicebank.text_file_encoding)
    }
    fn subbanks(&self) -> Vec<Arc<USubbank>> {
        self.subbanks.clone()
    }
    fn otos(&self) -> Vec<Arc<UOto>> {
        self.otos.clone()
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        true
    }
    /// Always an oto, so that otos never get in the way: the phonemizer and the acoustic model
    /// report unknown phonemes themselves.
    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        Some(Arc::new(UOto::dummy(phoneme)))
    }
    fn load_portrait(&self) -> Option<Vec<u8>> {
        let portrait = self.portrait();
        if portrait.is_empty() {
            return None;
        }
        std::fs::read(portrait).ok()
    }
    fn free_memory(&self) {
        log::info!("Freeing memory for singer {}", self.id());
        let _dml_scope = onnx::enter_dml_scope();
        let mut models = self.models.lock();
        models.acoustic = None;
        models.vocoder = None;
        models.pitch = None;
        models.variance = None;
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voicebank(dir: &Path) -> Voicebank {
        let mut voicebank = Voicebank::new(dir.join("character.txt"), dir);
        voicebank.id = "ds".into();
        voicebank.name = "DS".into();
        voicebank.singer_type = USingerType::DiffSinger;
        voicebank
    }

    #[test]
    fn a_voicebank_without_dsconfig_reports_the_missing_file() {
        let dir = tempfile::tempdir().unwrap();

        let singer = DiffSingerSinger::new(voicebank(dir.path()));

        assert_eq!(singer.errors().len(), 1);
        assert!(singer.errors()[0].starts_with("dsconfig.yaml not found at "));
        assert!(singer.otos().is_empty());
        assert!(singer.phoneme_tokenize("a").is_err());
    }

    #[test]
    fn phonemes_become_dummy_otos_and_tokens() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dsconfig.yaml"), "phonemes: phonemes.txt\nuse_lang_id: true\nlanguages: langs.json\n").unwrap();
        std::fs::write(dir.path().join("phonemes.txt"), "SP\nAP\nja/a\n").unwrap();
        std::fs::write(dir.path().join("langs.json"), r#"{"ja": 1, "en": 2}"#).unwrap();

        let singer = DiffSingerSinger::new(voicebank(dir.path()));

        assert!(singer.errors().is_empty());
        assert_eq!(singer.otos().iter().map(|o| o.alias.clone()).collect::<Vec<_>>(), vec!["SP", "AP", "ja/a"]);
        assert_eq!(singer.phoneme_tokenize("ja/a").unwrap(), 2);
        assert_eq!(singer.language_ids["en"], 2);
        assert_eq!(singer.try_get_oto("anything").unwrap().alias, "anything");
    }

    #[test]
    fn an_unknown_phoneme_names_the_phonemes_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dsconfig.yaml"), "phonemes: phonemes.txt\n").unwrap();
        std::fs::write(dir.path().join("phonemes.txt"), "SP\n").unwrap();

        let error = DiffSingerSinger::new(voicebank(dir.path())).phoneme_tokenize("zz").unwrap_err().to_string();

        assert!(error.starts_with("Phoneme \"zz\" isn't supported by acoustic model. Please check "));
    }
}
