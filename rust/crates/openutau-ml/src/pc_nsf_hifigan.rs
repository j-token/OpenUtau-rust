//! The pc-nsf-hifigan vocoder package that Hifisampler and Worldline-R2 voice with (C#
//! `HifiVocoder` in `Classic/Hifisampler/HifiSampler.cs`, and the vocoder half of Worldline-R2):
//! mel [1, T, bins] and f0 [1, T] Hz to a waveform.

use std::sync::Arc;

use once_cell::sync::OnceCell;

use openutau_render::classic::R2_VOCODER_PACKAGE_ID;

use crate::onnx::{self, OnnxRunnerChoice, SharedSession};
use crate::package;
use crate::vocoder_config::DsVocoderConfig;

pub const PACKAGE_ID: &str = R2_VOCODER_PACKAGE_ID;

pub struct PcNsfHifigan {
    pub config: DsVocoderConfig,
    session: SharedSession,
}

static INSTANCE: OnceCell<Arc<PcNsfHifigan>> = OnceCell::new();

impl PcNsfHifigan {
    /// The installed package's vocoder, loaded once. Fails when the package is missing.
    pub fn instance() -> anyhow::Result<Arc<PcNsfHifigan>> {
        INSTANCE.get_or_try_init(|| Self::load().map(Arc::new)).cloned()
    }

    fn load() -> anyhow::Result<Self> {
        let config_path = package::installed_path(PACKAGE_ID).map(|d| d.join("vocoder.yaml")).filter(|p| p.is_file());
        let Some(config_path) = config_path else {
            return Err(package::missing_package(&[PACKAGE_ID]));
        };
        let config = DsVocoderConfig::load(&config_path)?;
        let session = onnx::session_from_file(&config_path.with_file_name(&config.model), OnnxRunnerChoice::Default)?;
        Ok(Self { config, session: SharedSession::new(session) })
    }

    /// `mel` holds `frames` rows of `bins`; `f0` one value per frame.
    pub fn synthesize(&self, mel: Vec<f32>, bins: usize, f0: Vec<f32>) -> anyhow::Result<Vec<f32>> {
        let frames = f0.len();
        if frames == 0 {
            return Ok(Vec::new());
        }
        anyhow::ensure!(mel.len() == frames * bins, "{} mel values for {frames} frames of {bins} bins.", mel.len());
        self.session.run(|session| {
            let outputs = session.run(vec![("mel", onnx::tensor(&[1, frames, bins], mel)?), ("f0", onnx::tensor(&[1, frames], f0)?)])?;
            onnx::extract::<f32>(&outputs[0])
        })
    }
}
