//! `DiffSingerVocoder.cs` (`DsVocoder`): a vocoder package folder with its `vocoder.yaml`.

use std::path::{Path, PathBuf};

use anyhow::Context;
use openutau_ml::onnx::OnnxRunnerChoice;
use openutau_ml::vocoder_config::DsVocoderConfig;
use openutau_render::renderer::MessageCustomizableError;
use xxhash_rust::xxh64::xxh64;

use crate::tensor::OnnxModel;
use crate::utils;

const DOWNLOAD_VOCODER_KEY: &str = "<translate:errors.diffsinger.downloadvocoder>";

pub struct DsVocoder {
    pub location: PathBuf,
    pub config: DsVocoderConfig,
    pub hash: u64,
    pub model: OnnxModel,
}

impl DsVocoder {
    /// Errors carry the translatable "download a vocoder" hint. C# also passes the folder name
    /// and the vocoder wiki URL as message arguments, which `MessageCustomizableError` has no
    /// place for; they go into the detail.
    pub fn new(location: &Path) -> anyhow::Result<DsVocoder> {
        let hint = |message: String, cause: &anyhow::Error| -> anyhow::Error {
            let folder = location.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let detail = format!("{cause:#}\n{folder}\nhttps://github.com/xunmengshe/OpenUtau/wiki/Vocoders");
            MessageCustomizableError::new(message, DOWNLOAD_VOCODER_KEY, Some(detail)).into()
        };
        let load = || -> anyhow::Result<(DsVocoderConfig, Vec<u8>)> {
            let config_path = location.join("vocoder.yaml");
            let config: DsVocoderConfig = serde_yaml::from_str(&utils::read_utf8(&config_path)?)?;
            let model_path = location.join(&config.model);
            let model = std::fs::read(&model_path).with_context(|| format!("Could not find file '{}'.", model_path.display()))?;
            Ok((config, model))
        };
        let (config, model) = load().map_err(|e| hint(format!("Error loading vocoder from \"{}\"", location.display()), &e))?;
        if config.num_mel_bins < 1 || config.num_mel_bins > DsVocoderConfig::MAX_MEL_BINS {
            let cause = anyhow::anyhow!("num_mel_bins must be between 1 and {}, got {}", DsVocoderConfig::MAX_MEL_BINS, config.num_mel_bins);
            return Err(hint(format!("Invalid num_mel_bins in \"{}\"", location.join("vocoder.yaml").display()), &cause));
        }
        let hash = xxh64(&model, 0);
        let model = OnnxModel::from_memory(&model, OnnxRunnerChoice::Default)?;
        Ok(DsVocoder { location: location.to_path_buf(), config, hash, model })
    }

    pub fn frame_ms(&self) -> f32 {
        self.config.frame_ms()
    }
}
