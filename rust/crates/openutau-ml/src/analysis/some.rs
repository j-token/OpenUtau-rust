//! SOME singing-to-MIDI (C# `Analysis/Some.cs`): one ONNX model from the "some" package that maps a
//! waveform to note pitches, durations and rests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use openutau_render::renderer::MessageCustomizableError;
use ort::session::RunOptions;

use crate::onnx::{self, OnnxRunnerChoice, SharedSession};
use crate::package;

use super::midi_extractor::{Cancelled, MidiExtractor};
use super::transcribed_note::TranscribedNote;

const PACKAGE_ID: &str = "some";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct SomeConfig {
    pub model: String,
    pub sample_rate: u32,
}

impl Default for SomeConfig {
    fn default() -> Self {
        Self { model: "model.onnx".into(), sample_rate: 44100 }
    }
}

/// C# `Some`, renamed because `Some` is the prelude's option constructor.
pub struct SomeTranscriber {
    session: SharedSession,
    run_options: RunOptions,
    interrupted: AtomicBool,
    config: SomeConfig,
}

impl SomeTranscriber {
    /// Whether some.yaml is installed, without loading the model.
    pub fn is_installed(location: Option<&Path>) -> bool {
        Self::location(location).is_some_and(|l| l.join("some.yaml").is_file())
    }

    fn location(location: Option<&Path>) -> Option<PathBuf> {
        location.map(Path::to_path_buf).or_else(|| package::installed_path(PACKAGE_ID))
    }

    pub fn new(location: Option<&Path>) -> anyhow::Result<Self> {
        let Some(yaml_path) = Self::location(location).map(|l| l.join("some.yaml")).filter(|p| p.is_file()) else {
            return Err(MessageCustomizableError::new("SOME not found", "<translate:errors.failed.transcribe.some>", None).into());
        };
        let config: SomeConfig = serde_yaml::from_str(&std::fs::read_to_string(&yaml_path)?)?;
        let session = onnx::session_from_file(&yaml_path.with_file_name(&config.model), OnnxRunnerChoice::Default)?;
        Ok(Self { session: SharedSession::new(session), run_options: RunOptions::new()?, interrupted: AtomicBool::new(false), config })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SomeOptions;

impl MidiExtractor for SomeTranscriber {
    type Options = SomeOptions;

    fn expected_sample_rate(&self) -> u32 {
        self.config.sample_rate
    }

    fn transcribe_waveform(&self, samples: &[f32], _: &SomeOptions) -> anyhow::Result<Vec<TranscribedNote>> {
        let waveform = onnx::tensor(&[1, samples.len()], samples.to_vec())?;
        let result = self.session.run(|session| {
            let outputs = session.run_with_options(vec![("waveform", waveform)], &self.run_options)?;
            let midi = onnx::extract::<f32>(onnx::output(&outputs, "note_midi")?)?;
            let rest = onnx::extract::<bool>(onnx::output(&outputs, "note_rest")?)?;
            let duration = onnx::extract::<f32>(onnx::output(&outputs, "note_dur")?)?;
            Ok(midi.iter().zip(&rest).zip(&duration).map(|((&m, &r), &d)| TranscribedNote::new(d, m, !r)).collect())
        });
        match result {
            Err(_) if self.interrupted.load(Ordering::SeqCst) => Err(Cancelled.into()),
            other => other,
        }
    }

    fn interrupt(&self) {
        self.interrupted.store(true, Ordering::SeqCst);
        if let Err(e) = self.run_options.terminate() {
            log::warn!("Failed to interrupt SOME: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_some_yaml_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();

        assert!(!SomeTranscriber::is_installed(Some(dir.path())));
        assert!(SomeTranscriber::new(Some(dir.path())).is_err());
    }
}
