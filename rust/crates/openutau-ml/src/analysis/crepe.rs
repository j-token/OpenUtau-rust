//! CREPE pitch tracking with the embedded tiny model (C# `Analysis/Crepe/Crepe.cs`), used to
//! regenerate .frq files.

use parking_lot::Mutex;

use ort::session::Session;

use crate::onnx::{self, OnnxRunnerChoice};

use super::resample;

const MODEL_SAMPLE_RATE: u32 = 16000;
const FRAME_SIZE: usize = 1024;
const ACTIVATION_SIZE: usize = 360;
const TRANSITION_DISTANCE: usize = 12;

static TINY_MODEL: &[u8] = include_bytes!("../../../../../OpenUtau.Core/Analysis/Crepe/tiny.onnx");

pub const DEFAULT_THRESHOLD: f64 = 0.21;

pub struct Crepe {
    session: Mutex<Session>,
    cents_mapping: Vec<f64>,
}

impl Crepe {
    pub fn new() -> anyhow::Result<Self> {
        let session = onnx::session_from_memory(TINY_MODEL, OnnxRunnerChoice::Cpu)?;
        let cents_mapping = (0..ACTIVATION_SIZE).map(|i| i as f64 * 20.0 + 1997.3794084376191).collect();
        Ok(Self { session: Mutex::new(session), cents_mapping })
    }

    /// f0 in Hz every `step_ms`, 0 where the model is not confident above `threshold`.
    pub fn compute_f0(&self, samples: &[f32], sample_rate: u32, step_ms: f64, threshold: f64) -> anyhow::Result<Vec<f64>> {
        let samples = resample(samples, sample_rate, MODEL_SAMPLE_RATE);
        let (length, frames) = to_frames(&samples, step_ms);
        if length == 0 {
            return Ok(Vec::new());
        }
        let activations = {
            let mut session = self.session.lock();
            let outputs = session.run(vec![("input", onnx::tensor(&[length, FRAME_SIZE], frames)?)])?;
            onnx::extract::<f32>(&outputs[0])?
        };
        let path = viterbi_path(&activations, length);
        Ok((0..length)
            .map(|i| {
                let frame = &activations[i * ACTIVATION_SIZE..(i + 1) * ACTIVATION_SIZE];
                let cents = self.cents(frame, path[i]);
                let confidence = frame[path[i]];
                let is_confident = cents.is_normal() && confidence.is_normal() && confidence as f64 > threshold;
                if is_confident { 10.0 * 2f64.powf(cents / 1200.0) } else { 0.0 }
            })
            .collect())
    }

    fn cents(&self, activations: &[f32], index: usize) -> f64 {
        let range = index.saturating_sub(4)..(index + 5).min(activations.len());
        let weighted: f64 = range.clone().map(|i| activations[i] as f64 * self.cents_mapping[i]).sum();
        let weights: f64 = range.map(|i| activations[i] as f64).sum();
        weighted / weights
    }
}

/// Centered frames every `step_ms`, each normalized to zero mean and unit variance.
fn to_frames(samples: &[f32], step_ms: f64) -> (usize, Vec<f32>) {
    let mut padded = vec![0.0f32; samples.len() + FRAME_SIZE];
    padded[FRAME_SIZE / 2..FRAME_SIZE / 2 + samples.len()].copy_from_slice(samples);
    let hop_size = (MODEL_SAMPLE_RATE as f64 * step_ms / 1000.0) as usize;
    let length = samples.len() / hop_size.max(1);
    let mut frames = vec![0.0f32; length * FRAME_SIZE];
    for (i, frame) in frames.chunks_mut(FRAME_SIZE).enumerate() {
        frame.copy_from_slice(&padded[i * hop_size..i * hop_size + FRAME_SIZE]);
        let average = frame.iter().map(|&v| v as f64).sum::<f64>() / FRAME_SIZE as f64;
        let std = (frame.iter().map(|&v| (v as f64 - average).powi(2)).sum::<f64>() / FRAME_SIZE as f64).sqrt();
        for v in frame.iter_mut() {
            *v = ((*v as f64 - average) / std) as f32;
        }
    }
    (length, frames)
}

/// The most likely bin per frame under a transition prior that favors nearby bins. As in the C#,
/// the prior probability is never updated, so each frame is decided on its own.
fn viterbi_path(activations: &[f32], length: usize) -> Vec<usize> {
    let prob = vec![(1.0 / ACTIVATION_SIZE as f64).ln() as f32; ACTIVATION_SIZE];
    let mut transitions = vec![0.0f32; ACTIVATION_SIZE * ACTIVATION_SIZE];
    for i in 0..ACTIVATION_SIZE {
        let (low, high) = (i.saturating_sub(TRANSITION_DISTANCE), (i + TRANSITION_DISTANCE).min(ACTIVATION_SIZE));
        let row = &mut transitions[i * ACTIVATION_SIZE..(i + 1) * ACTIVATION_SIZE];
        let mut sum = 0.0f32;
        for j in low..high {
            row[j] = (TRANSITION_DISTANCE - i.abs_diff(j)) as f32;
            sum += row[j];
        }
        for j in low..high {
            row[j] = (row[j] / sum).ln();
        }
    }
    let mut next_prob = vec![0.0f32; ACTIVATION_SIZE];
    (0..length)
        .map(|i| {
            let activation = &activations[i * ACTIVATION_SIZE..(i + 1) * ACTIVATION_SIZE];
            for (j, next) in next_prob.iter_mut().enumerate() {
                let (low, high) = (j.saturating_sub(TRANSITION_DISTANCE), (j + TRANSITION_DISTANCE).min(ACTIVATION_SIZE));
                *next = (low..high)
                    .map(|k| (prob[k] as f64 + transitions[j * ACTIVATION_SIZE + k] as f64 + (activation[k] as f64).ln()) as f32)
                    .fold(f32::MIN, f32::max);
            }
            arg_max(&next_prob)
        })
        .collect()
}

/// The first maximum; NaN never wins.
fn arg_max(values: &[f32]) -> usize {
    let mut index = 0;
    let mut best = f32::MIN;
    for (i, &v) in values.iter().enumerate() {
        if best < v {
            index = i;
            best = v;
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_centered_and_normalized() {
        let samples: Vec<f32> = (0..1600).map(|i| (i % 7) as f32).collect();

        let (length, frames) = to_frames(&samples, 10.0);

        assert_eq!(length, 10);
        let frame = &frames[FRAME_SIZE * 5..FRAME_SIZE * 6];
        let mean = frame.iter().map(|&v| v as f64).sum::<f64>() / FRAME_SIZE as f64;
        let variance = frame.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / FRAME_SIZE as f64;
        assert!(mean.abs() < 1e-5);
        assert!((variance - 1.0).abs() < 1e-4);
    }

    #[test]
    fn the_path_follows_each_frames_peak() {
        let mut activations = vec![0.01f32; ACTIVATION_SIZE * 2];
        activations[100] = 0.9;
        activations[ACTIVATION_SIZE + 200] = 0.9;

        assert_eq!(viterbi_path(&activations, 2), vec![100, 200]);
    }

    #[test]
    fn a_440_hz_tone_tracks_near_440_hz() {
        let crepe = Crepe::new().unwrap();
        let samples: Vec<f32> = (0..44100).map(|i| (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44100.0).sin() as f32 * 0.5).collect();

        let f0 = crepe.compute_f0(&samples, 44100, 10.0, DEFAULT_THRESHOLD).unwrap();

        assert_eq!(f0.len(), 100);
        let voiced: Vec<f64> = f0[10..90].to_vec();
        assert!(voiced.iter().all(|&f| (f - 440.0).abs() < 10.0), "{voiced:?}");
    }
}
