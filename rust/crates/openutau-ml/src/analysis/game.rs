//! GAME singing-to-MIDI (C# `Analysis/Game.cs`, `IGameBackend.cs`, `GameBackendFactory.cs`): a
//! [`MidiExtractor`] over a pluggable backend, ONNX ([`GameOnnxBackend`]) or the GAME-ggml CLI
//! ([`GameGgmlBackend`]), picked from the user's preference and what is installed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Context;
use serde::Deserialize;

use openutau_core::util::{path_manager::PathManager, preferences};

use crate::package::{self, GAME_PACKAGE_ID};

pub use super::game_ggml::GameGgmlBackend;
pub use super::game_onnx::GameOnnxBackend;
use super::midi_extractor::{Cancelled, MidiExtractor};
use super::transcribed_note::TranscribedNote;

pub const DOWNLOAD_URL: &str = "https://github.com/openvpi/GAME/releases/tag/oudep";
pub const ONNX_BACKEND: &str = "onnx";
pub const GGML_BACKEND: &str = "ggml";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct GameConfig {
    #[serde(rename = "samplerate")]
    pub sample_rate: u32,
    pub timestep: f32,
    pub languages: Option<HashMap<String, i32>>,
    #[serde(rename = "loop")]
    pub is_loop: bool,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self { sample_rate: 44100, timestep: 0.01, languages: None, is_loop: true }
    }
}

impl GameConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
        serde_json::from_str(&text).context("Failed to parse GAME config.json")
    }

    /// The id of `language_code`, 0 (universal) when unknown.
    pub fn language_id(&self, language_code: Option<&str>) -> i32 {
        language_code.and_then(|code| self.languages.as_ref()?.get(code).copied()).unwrap_or(0)
    }
}

/// Inference parameters, as infer.py's CLI options.
#[derive(Clone, Debug, PartialEq)]
pub struct GameOptions {
    /// e.g. "en", "zh"; `None` for universal.
    pub language_code: Option<String>,
    /// D3PM sampling steps (--nsteps).
    pub sampling_steps: i32,
    /// --seg-threshold.
    pub boundary_threshold: f32,
    /// In frames (--seg-radius).
    pub boundary_radius: i32,
    /// Note presence threshold (--est-threshold).
    pub score_threshold: f32,
    /// D3PM boundary removal seed, 0 for random. Only the GGML backend honors it.
    pub seed: u64,
}

impl Default for GameOptions {
    fn default() -> Self {
        Self { language_code: None, sampling_steps: 8, boundary_threshold: 0.2, boundary_radius: 2, score_threshold: 0.2, seed: 0 }
    }
}

/// C# `IGameBackend`. Backends load lazily and transcribe one preprocessed (mono, expected rate)
/// waveform or a batch of them.
pub trait GameBackend: Send + Sync {
    /// "ONNX" or "GGML".
    fn name(&self) -> &'static str;
    fn config(&self) -> &GameConfig;
    fn ensure_loaded(&self) -> anyhow::Result<()>;
    fn run_inference(&self, samples: &[f32], options: &GameOptions) -> anyhow::Result<Vec<TranscribedNote>>;
    fn run_inference_batch(&self, batch: &[&[f32]], options: &GameOptions) -> anyhow::Result<Vec<Vec<TranscribedNote>>> {
        batch.iter().map(|samples| self.run_inference(samples, options)).collect()
    }
    fn supports_batch(&self) -> bool {
        false
    }
    fn interrupt(&self);
}

pub fn is_any_installed() -> bool {
    GameOnnxBackend::is_installed(None) || GameGgmlBackend::is_installed(None)
}

/// The user's backend when installed, else whichever is installed (ONNX first), else "".
pub fn resolve_choice() -> &'static str {
    let preferred = preferences::get().game_backend.clone();
    let (onnx, ggml) = (GameOnnxBackend::is_installed(None), GameGgmlBackend::is_installed(None));
    match preferred.as_str() {
        GGML_BACKEND if ggml => GGML_BACKEND,
        ONNX_BACKEND if onnx => ONNX_BACKEND,
        _ if onnx => ONNX_BACKEND,
        _ if ggml => GGML_BACKEND,
        _ => "",
    }
}

pub fn resolved_backend_name() -> &'static str {
    match resolve_choice() {
        GGML_BACKEND => "GGML",
        ONNX_BACKEND => "ONNX",
        _ => "(none)",
    }
}

/// The config of the backend that will run. Never the ONNX package's when only GGML is installed.
pub fn load_resolved_config() -> anyhow::Result<GameConfig> {
    match resolve_choice() {
        ONNX_BACKEND => GameConfig::load(&onnx_location()?.join("config.json")),
        GGML_BACKEND => GameGgmlBackend::load_config(None),
        _ => Err(package::missing_package(&[GAME_PACKAGE_ID])),
    }
}

pub fn create_backend() -> anyhow::Result<Box<dyn GameBackend>> {
    let choice = resolve_choice();
    log::info!("GAME: backend choice resolved to {choice}");
    match choice {
        ONNX_BACKEND => {
            let location = onnx_location()?;
            Ok(Box::new(GameOnnxBackend::new(GameConfig::load(&location.join("config.json"))?, location)))
        }
        GGML_BACKEND => Ok(Box::new(GameGgmlBackend::create()?)),
        _ => Err(package::missing_package(&[GAME_PACKAGE_ID])),
    }
}

fn onnx_location() -> anyhow::Result<std::path::PathBuf> {
    package::installed_path(GAME_PACKAGE_ID).ok_or_else(|| package::missing_package(&[GAME_PACKAGE_ID]))
}

pub struct Game {
    backend: Box<dyn GameBackend>,
    stopping: AtomicBool,
}

impl Game {
    pub fn is_installed(location: Option<&Path>) -> bool {
        match location {
            Some(location) => GameOnnxBackend::is_installed(Some(location)),
            None => is_any_installed(),
        }
    }

    /// The config only, without loading models; safe before showing a dialog.
    pub fn load_config(location: Option<&Path>) -> anyhow::Result<GameConfig> {
        let location = location.map(Path::to_path_buf).unwrap_or_else(|| PathManager::inst().dependency_path().join(GAME_PACKAGE_ID));
        GameConfig::load(&location.join("config.json"))
    }

    /// The user's preferred backend, or the ONNX models at `location` when they are there.
    pub fn new(location: Option<&Path>) -> anyhow::Result<Self> {
        let backend: Box<dyn GameBackend> = match location.filter(|l| GameOnnxBackend::is_installed(Some(l))) {
            Some(location) => Box::new(GameOnnxBackend::new(Self::load_config(Some(location))?, location.to_path_buf())),
            None => create_backend()?,
        };
        log::info!("GAME: active backend = {}", backend.name());
        Ok(Self { backend, stopping: AtomicBool::new(false) })
    }

    pub fn timestep(&self) -> f32 {
        self.backend.config().timestep
    }

    pub fn languages(&self) -> Option<&HashMap<String, i32>> {
        self.backend.config().languages.as_ref()
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    fn check_stopping(&self) -> anyhow::Result<()> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(Cancelled.into());
        }
        Ok(())
    }
}

impl MidiExtractor for Game {
    type Options = GameOptions;

    fn expected_sample_rate(&self) -> u32 {
        self.backend.config().sample_rate
    }

    fn supports_batch(&self) -> bool {
        self.backend.supports_batch()
    }

    fn transcribe_waveform(&self, samples: &[f32], options: &GameOptions) -> anyhow::Result<Vec<TranscribedNote>> {
        self.check_stopping()?;
        self.backend.run_inference(samples, options)
    }

    fn transcribe_waveform_batch(&self, batch: &[&[f32]], options: &GameOptions) -> anyhow::Result<Vec<Vec<TranscribedNote>>> {
        self.check_stopping()?;
        self.backend.run_inference_batch(batch, options)
    }

    fn interrupt(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.backend.interrupt();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_reads_game_json_keys() {
        let config: GameConfig = serde_json::from_str(r#"{"samplerate":32000,"timestep":0.02,"languages":{"zh":1},"loop":false}"#).unwrap();

        assert_eq!(config.sample_rate, 32000);
        assert_eq!(config.timestep, 0.02);
        assert!(!config.is_loop);
        assert_eq!(config.language_id(Some("zh")), 1);
        assert_eq!(config.language_id(Some("ja")), 0);
        assert_eq!(config.language_id(None), 0);
    }

    #[test]
    fn missing_config_keys_take_the_defaults() {
        let config: GameConfig = serde_json::from_str("{}").unwrap();

        assert_eq!(config, GameConfig::default());
    }
}
