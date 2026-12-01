//! Worldline-R2's neural half (C# `Classic/WorldlineRenderer.cs`): WORLD features to a mel with
//! the embedded mel.onnx, on CPU, then to audio with the pc-nsf-hifigan package.

use once_cell::sync::OnceCell;
use parking_lot::Mutex;

use openutau_render::classic::WorldlineR2Vocoder;
use ort::session::Session;

use crate::onnx::{self, OnnxRunnerChoice};
use crate::pc_nsf_hifigan::PcNsfHifigan;

static MEL_MODEL: &[u8] = include_bytes!("../../../../OpenUtau.Core/Classic/Data/mel.onnx");

/// Loads its models on first use, so a missing vocoder package fails only the render that
/// needs it.
#[derive(Default)]
pub struct WorldlineR2 {
    mel_session: OnceCell<Mutex<Session>>,
}

impl WorldlineR2 {
    pub fn new() -> Self {
        Self::default()
    }

    /// The mel ([1, frames, bins], row-major) and its bin count.
    pub fn mel(&self, f0: &[f32], sp_env: &[f32], ap: &[f32], sp_size: usize) -> anyhow::Result<(Vec<f32>, usize)> {
        let frames = f0.len();
        anyhow::ensure!(sp_env.len() == frames * sp_size && ap.len() == frames * sp_size, "WORLD features of {frames} frames do not match.");
        let session = self.mel_session.get_or_try_init(|| onnx::session_from_memory(MEL_MODEL, OnnxRunnerChoice::Cpu).map(Mutex::new))?;
        let mut session = session.lock();
        let outputs = session.run(vec![
            ("f0", onnx::tensor(&[1, frames], f0.to_vec())?),
            ("sp_env", onnx::tensor(&[1, frames, sp_size], sp_env.to_vec())?),
            ("ap", onnx::tensor(&[1, frames, sp_size], ap.to_vec())?),
        ])?;
        let (shape, mel) = onnx::extract_shaped::<f32>(onnx::output(&outputs, "mel")?)?;
        let bins = shape.last().copied().unwrap_or(0);
        Ok((mel, bins))
    }
}

impl WorldlineR2Vocoder for WorldlineR2 {
    fn synthesize(&self, f0: &[f32], sp_env: &[f32], ap: &[f32], sp_size: usize) -> anyhow::Result<Vec<f32>> {
        let (mel, bins) = self.mel(f0, sp_env, ap, sp_size)?;
        PcNsfHifigan::instance()?.synthesize(mel, bins, f0.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_mel_model_maps_world_features_to_one_mel_row_per_frame() {
        let (frames, sp_size) = (32, 1025);
        let f0 = vec![220.0f32; frames];
        let sp_env = vec![1e-4f32; frames * sp_size];
        let ap = vec![0.5f32; frames * sp_size];

        let (mel, bins) = WorldlineR2::new().mel(&f0, &sp_env, &ap, sp_size).unwrap();

        assert!(bins > 0);
        assert_eq!(mel.len(), frames * bins);
        assert!(mel.iter().all(|v| v.is_finite()));
    }

    #[test]
    #[ignore = "needs the pc_nsf_hifigan_44.1k_hop512_128bin_2025.02 package installed"]
    fn the_installed_vocoder_renders_512_samples_per_frame() {
        let (frames, sp_size) = (32, 1025);

        let audio = WorldlineR2::new().synthesize(&vec![220.0; frames], &vec![1e-4; frames * sp_size], &vec![0.5; frames * sp_size], sp_size).unwrap();

        assert_eq!(audio.len(), frames * 512);
    }
}
