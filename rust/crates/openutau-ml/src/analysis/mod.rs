//! Audio analysis models (C# `OpenUtau.Core/Analysis`).

pub mod audio_slicer;
pub mod crepe;
pub mod game;
mod game_ggml;
mod game_onnx;
pub mod hnsep;
pub mod hnsep_cache;
pub mod midi_extractor;
pub mod rmvpe;
pub mod some;
pub mod transcribed_note;

use std::sync::Arc;

use openutau_audio::sample_provider::{read_all, VecSampleProvider, WdlResamplingProvider};

/// Mono samples at another rate, through NAudio's WDL resampler as the C# does.
pub(crate) fn resample(samples: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate {
        return samples.to_vec();
    }
    let source = VecSampleProvider::new(Arc::new(samples.to_vec()), from_rate, 1);
    let mut resampler = WdlResamplingProvider::new(source, to_rate);
    read_all(&mut resampler, to_rate as usize)
}

/// Interleaved samples `[start, end)` (in frames) averaged to mono.
pub(crate) fn to_mono_range(samples: &[f32], start: usize, end: usize, channels: usize) -> Vec<f32> {
    (start..end)
        .map(|i| samples[i * channels..(i + 1) * channels].iter().sum::<f32>() / channels as f32)
        .collect()
}
