//! Harmonic/noise separation with the hnsep network (C# `Analysis/Hnsep.cs`; yxlllc/vocal-remover,
//! MIT, derived from tsurumeso/vocal-remover). The network predicts a complex mask on an STFT; the
//! STFT and ISTFT here reproduce torch.stft / torch.istft (periodic Hann, center=True with zero
//! padding) so only the network runs in ONNX. The model ships as the "hnsep_240512" package:
//! hnsep.yaml ([`HnsepConfig`]) plus the ONNX file, whose input and output are
//! [1, 2 (re, im), n_fft/2+1, frames].

use std::path::Path;
use std::sync::Arc;

use once_cell::sync::OnceCell;
use rayon::prelude::*;
use realfft::num_complex::Complex;
use realfft::RealFftPlanner;
use serde::Deserialize;

use openutau_render::classic::{HarmonicSeparator, HNSEP_PACKAGE_ID};

use crate::onnx::{self, OnnxRunnerChoice, SharedSession};
use crate::package;

use super::hnsep_cache;

/// The network wants frames in multiples of 32.
const SEGMENT_FRAMES: usize = 32;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct HnsepConfig {
    pub model: String,
    pub sample_rate: i32,
    pub n_fft: usize,
    pub hop_length: usize,
}

impl Default for HnsepConfig {
    fn default() -> Self {
        Self { model: "model.onnx".into(), sample_rate: 44100, n_fft: 2048, hop_length: 512 }
    }
}

/// The network input: the spectrum as [1, 2 (re, im), bins, frames], row-major.
pub struct SpectrumTensor {
    pub bins: usize,
    pub frames: usize,
    pub data: Vec<f32>,
}

pub struct Hnsep {
    session: SharedSession,
    input_name: String,
    config: HnsepConfig,
    window: Vec<f64>,
}

static INSTANCE: OnceCell<Arc<Hnsep>> = OnceCell::new();

impl Hnsep {
    pub fn new(model_path: &Path, config: HnsepConfig) -> anyhow::Result<Self> {
        let session = onnx::session_from_file(model_path, OnnxRunnerChoice::Default)?;
        let input_name = session.inputs().first().map(|i| i.name().to_string()).unwrap_or_default();
        let window = periodic_hann(config.n_fft);
        Ok(Self { session: SharedSession::new(session), input_name, config, window })
    }

    /// The installed package's model, loaded once. Fails when the package is missing.
    pub fn instance() -> anyhow::Result<Arc<Hnsep>> {
        INSTANCE.get_or_try_init(|| Self::load().map(Arc::new)).cloned()
    }

    fn load() -> anyhow::Result<Self> {
        let dir = package::installed_path(HNSEP_PACKAGE_ID);
        let Some(config_path) = dir.as_ref().map(|d| d.join("hnsep.yaml")).filter(|p| p.is_file()) else {
            return Err(package::missing_package(&[HNSEP_PACKAGE_ID]));
        };
        let config: HnsepConfig = serde_yaml::from_str(&std::fs::read_to_string(&config_path)?)?;
        let model_path = config_path.with_file_name(&config.model);
        Self::new(&model_path, config)
    }

    pub fn sample_rate(&self) -> i32 {
        self.config.sample_rate
    }

    /// The harmonic part of `x` (same length, at [`Hnsep::sample_rate`]); the noise part is `x`
    /// minus it.
    pub fn harmonic(&self, x: &[f32]) -> anyhow::Result<Vec<f32>> {
        separate(x, self.config.n_fft, self.config.hop_length, &self.window, |input| self.run(input))
    }

    fn run(&self, input: SpectrumTensor) -> anyhow::Result<Vec<f32>> {
        self.session.run(|session| {
            let value = onnx::tensor(&[1, 2, input.bins, input.frames], input.data)?;
            let outputs = session.run(vec![(self.input_name.as_str(), value)])?;
            onnx::extract::<f32>(&outputs[0])
        })
    }
}

impl HarmonicSeparator for Hnsep {
    fn sample_rate(&self) -> i32 {
        self.config.sample_rate
    }

    fn harmonic(&self, source_file: &str, samples: &[f32]) -> anyhow::Result<Vec<f32>> {
        hnsep_cache::harmonic(source_file, samples, |s| Hnsep::harmonic(self, s))
    }
}

/// Loads the package on first use, so that registering costs nothing and a missing package fails
/// the render that needs it.
pub struct LazyHnsep;

impl HarmonicSeparator for LazyHnsep {
    fn sample_rate(&self) -> i32 {
        Hnsep::instance().map(|h| h.config.sample_rate).unwrap_or(HnsepConfig::default().sample_rate)
    }

    fn harmonic(&self, source_file: &str, samples: &[f32]) -> anyhow::Result<Vec<f32>> {
        HarmonicSeparator::harmonic(Hnsep::instance()?.as_ref(), source_file, samples)
    }
}

pub fn periodic_hann(n: usize) -> Vec<f64> {
    (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()).collect()
}

/// STFT, mask, ISTFT. `predict_mask` maps the spectrum to a complex mask of the same layout (the
/// network, or a stand-in in tests).
pub fn separate(
    x: &[f32],
    nfft: usize,
    hop: usize,
    window: &[f64],
    predict_mask: impl FnOnce(SpectrumTensor) -> anyhow::Result<Vec<f32>>,
) -> anyhow::Result<Vec<f32>> {
    let bins = nfft / 2 + 1;
    let total = x.len();

    // Pad to a whole number of network segments, as hnsep's predict_fromaudio.
    let segment = SEGMENT_FRAMES * hop;
    let t1 = total + hop;
    let pad = segment * ((t1 - 1) / segment + 1) - t1;
    let left = pad / 2 / hop * hop;
    let length = total + pad;
    let frames = 1 + length / hop;

    let mut padded = vec![0.0f64; length + nfft];
    for (i, &v) in x.iter().enumerate() {
        padded[nfft / 2 + left + i] = v as f64;
    }
    let mut planner = RealFftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(nfft);
    let inverse = planner.plan_fft_inverse(nfft);

    let mut spectrum = vec![Complex::new(0.0, 0.0); frames * bins];
    spectrum.par_chunks_mut(bins).enumerate().for_each_init(
        || vec![0.0f64; nfft],
        |buffer, (m, out)| {
            for i in 0..nfft {
                buffer[i] = padded[m * hop + i] * window[i];
            }
            forward.process(buffer, out).expect("buffer sizes match the plan");
        },
    );
    let mut input = vec![0.0f32; 2 * bins * frames];
    for m in 0..frames {
        for k in 0..bins {
            let c = spectrum[m * bins + k];
            input[k * frames + m] = c.re as f32;
            input[(bins + k) * frames + m] = c.im as f32;
        }
    }

    let mask = predict_mask(SpectrumTensor { bins, frames, data: input })?;
    anyhow::ensure!(mask.len() == 2 * bins * frames, "The mask has {} values, expected {}.", mask.len(), 2 * bins * frames);

    // Inverse frames in parallel, then overlap-add in order, divided by the summed squared window.
    let mut frame_out = vec![0.0f64; frames * nfft];
    frame_out.par_chunks_mut(nfft).enumerate().for_each_init(
        || vec![Complex::new(0.0, 0.0); bins],
        |frame, (m, out)| {
            for k in 0..bins {
                frame[k] = spectrum[m * bins + k] * Complex::new(mask[k * frames + m] as f64, mask[(bins + k) * frames + m] as f64);
            }
            // DC and Nyquist are real for a real signal; realfft rejects them otherwise.
            frame[0].im = 0.0;
            frame[bins - 1].im = 0.0;
            inverse.process(frame, out).expect("buffer sizes match the plan");
            for i in 0..nfft {
                out[i] = out[i] / nfft as f64 * window[i];
            }
        },
    );
    let mut y = vec![0.0f64; length + nfft];
    let mut window_sum = vec![0.0f64; length + nfft];
    for m in 0..frames {
        let p = m * hop;
        for i in 0..nfft {
            y[p + i] += frame_out[m * nfft + i];
            window_sum[p + i] += window[i] * window[i];
        }
    }
    Ok((0..total)
        .map(|i| {
            let j = nfft / 2 + left + i;
            if window_sum[j] > 1e-11 { (y[j] / window_sum[j]) as f32 } else { 0.0 }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NFFT: usize = 2048;
    const HOP: usize = 512;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
        (0..n).map(|_| rng.gen_range(-1.0f32..1.0)).collect()
    }

    fn constant_mask(re: f32, im: f32) -> impl FnOnce(SpectrumTensor) -> anyhow::Result<Vec<f32>> {
        move |input| {
            let half = input.data.len() / 2;
            Ok([vec![re; half], vec![im; half]].concat())
        }
    }

    #[test]
    fn a_real_mask_scales_the_signal() {
        let x = noise(44100 * 3 + 123, 1);

        for gain in [1.0f32, 0.5] {
            let y = separate(&x, NFFT, HOP, &periodic_hann(NFFT), constant_mask(gain, 0.0)).unwrap();

            assert_eq!(y.len(), x.len());
            let max_error = x.iter().zip(&y).map(|(a, b)| (a * gain - b).abs()).fold(0.0f32, f32::max);
            assert!(max_error < 1e-5, "max error {max_error}");
        }
    }

    #[test]
    fn an_imaginary_mask_delays_a_sinusoid_by_a_quarter_period() {
        let w = 2.0 * std::f64::consts::PI * 100.0 / NFFT as f64;
        let x: Vec<f32> = (0..44100).map(|i| (w * i as f64).cos() as f32).collect();

        let y = separate(&x, NFFT, HOP, &periodic_hann(NFFT), constant_mask(0.0, 1.0)).unwrap();

        for i in NFFT..x.len() - NFFT {
            assert!((-(w * i as f64).sin() - y[i] as f64).abs() < 1e-4, "sample {i}");
        }
    }

    #[test]
    fn the_network_input_is_the_stft_in_whole_segments() {
        let x: Vec<f32> = (0..44100).map(|i| (2.0 * std::f64::consts::PI * 100.0 * i as f64 / NFFT as f64).sin() as f32).collect();
        let mut calls = 0;

        separate(&x, NFFT, HOP, &periodic_hann(NFFT), |input| {
            calls += 1;
            let (bins, frames) = (input.bins, input.frames);
            assert_eq!(bins, NFFT / 2 + 1);
            assert_eq!(frames % 32, 0);
            for m in 4..frames - 4 {
                let power = |k: usize| input.data[k * frames + m].powi(2) + input.data[(bins + k) * frames + m].powi(2);
                let peak = (0..bins).max_by(|&a, &b| power(a).total_cmp(&power(b))).unwrap();
                assert_eq!(peak, 100);
            }
            constant_mask(1.0, 0.0)(input)
        })
        .unwrap();

        assert_eq!(calls, 1);
    }

    #[test]
    #[ignore = "needs the hnsep_240512 package installed"]
    fn the_installed_model_keeps_a_harmonic_tone_and_its_length() {
        let hnsep = Hnsep::instance().unwrap();
        let x: Vec<f32> = (0..44100).map(|i| (0.3 * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 44100.0).sin()) as f32).collect();

        let h = hnsep.harmonic(&x).unwrap();

        assert_eq!(h.len(), x.len());
        let energy = |v: &[f32]| v.iter().map(|s| (s * s) as f64).sum::<f64>();
        assert!(energy(&h) > 0.5 * energy(&x));
    }

    #[test]
    fn config_keys_override_the_defaults() {
        let config: HnsepConfig = serde_yaml::from_str("model: hnsep.onnx\nhop_length: 256\n").unwrap();

        assert_eq!(config, HnsepConfig { model: "hnsep.onnx".into(), sample_rate: 44100, n_fft: 2048, hop_length: 256 });
    }
}
