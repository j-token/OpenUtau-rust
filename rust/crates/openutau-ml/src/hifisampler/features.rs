// Ported from hifisampler's backend/resampler.py (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.

use super::config::HifiSamplerConfig;
use super::dsp::max_abs_f32;
use super::mel::{log_compress, MelSpectrogram};
use super::rd_tension;

/// Breathiness, voicing, tension and gender per analysis frame of the source (at
/// `origin_hop_size`), in OpenUtau's curve units (C# `HifiSourceCurves`): breathiness -100..100
/// (noise gain 0..1..3, as Worldline-R), voicing 0..100 (harmonic gain v / 100), tension
/// -100..100, gender -100..100 (formants down 12 cents per unit, as Worldline-R). They take the
/// place of hifisampler's Hb / Hv / Ht / g flags.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceCurves {
    pub breathiness: Vec<f64>,
    pub voicing: Vec<f64>,
    pub tension: Vec<f64>,
    pub gender: Vec<f64>,
    /// The note's pitch (MIDI) at each source frame, where tension places its gains.
    pub target_pitch: Vec<f64>,
    pub hop: usize,
}

impl SourceCurves {
    pub fn constant(frames: usize, breathiness: f64, voicing: f64, tension: f64, hop: usize, gender: f64, target_pitch: f64) -> Self {
        Self {
            breathiness: vec![breathiness; frames],
            voicing: vec![voicing; frames],
            tension: vec![tension; frames],
            gender: vec![gender; frames],
            target_pitch: vec![target_pitch; frames],
            hop,
        }
    }

    pub fn has_tension(&self) -> bool {
        self.tension.iter().any(|&t| t != 0.0)
    }

    /// Whether the harmonic / noise split is needed at any frame (_needs_hnsep_separation).
    pub fn needs_separation(&self) -> bool {
        self.has_tension() || self.breathiness.iter().zip(&self.voicing).any(|(&b, &v)| noise_gain(b) != v / 100.0)
    }

    pub fn is_default(&self) -> bool {
        self.breathiness.iter().all(|&b| b == 0.0) && self.voicing.iter().all(|&v| v == 100.0) && !self.has_tension()
    }

    /// A curve at a sample position, linear between frame centers (sample (m + 0.5) hop).
    pub fn at(&self, curve: &[f64], sample: f64) -> f64 {
        let Some(&last) = curve.last() else {
            return 0.0;
        };
        let position = (sample / self.hop as f64 - 0.5).clamp(0.0, (curve.len() - 1) as f64);
        let i = position as usize;
        if i >= curve.len() - 1 {
            return last;
        }
        curve[i] + (curve[i + 1] - curve[i]) * (position - i as f64)
    }
}

/// Worldline-R's breathiness gain: 1 + b / 100 below 0, 1 + 2 b / 100 above.
pub fn noise_gain(breathiness: f64) -> f64 {
    let b = breathiness.clamp(-100.0, 100.0);
    if b > 0.0 { 1.0 + 0.02 * b } else { 1.0 + 0.01 * b }
}

/// Resampler.generate_features (C# `HifiFeatures`): breath / voicing / tension on the source,
/// peak-scaled to at most 0.5, then the log mel at the analysis hop. With curves the gains vary
/// along the source and the tension tilt per STFT frame; constant curves are hifisampler's flags.
pub struct Features {
    /// Log mel, [frame][mel], at `origin_hop_size`.
    pub mel: Vec<Vec<f32>>,
    /// The gain applied before analysis, undone on the rendered audio.
    pub scale: f64,
}

impl Features {
    /// `harmonic` is the harmonic part of a signal (hnsep), only called when needed; `source_f0`
    /// the source's f0 (Hz, 0 unvoiced) on frames of [`rd_tension::HOP`], only called for tension.
    pub fn generate(
        wave: &[f32],
        curves: &SourceCurves,
        config: &HifiSamplerConfig,
        harmonic: impl FnOnce(&[f32]) -> anyhow::Result<Vec<f32>>,
        source_f0: impl FnOnce() -> anyhow::Result<Vec<f64>>,
    ) -> anyhow::Result<Self> {
        let mut x = wave.to_vec();
        if curves.needs_separation() {
            let h = harmonic(wave)?;
            let mut voiced: Vec<f32> =
                h.iter().enumerate().map(|(i, &v)| (curves.at(&curves.voicing, i as f64).clamp(0.0, 150.0) / 100.0 * v as f64) as f32).collect();
            if curves.has_tension() {
                voiced = rd_tension::apply(
                    &voiced,
                    &source_f0()?,
                    config.sample_rate,
                    |s| curves.at(&curves.tension, s).clamp(-100.0, 100.0),
                    |s| 440.0 * 2f64.powf((curves.at(&curves.target_pitch, s) - 69.0) / 12.0),
                );
            }
            for (i, v) in x.iter_mut().enumerate() {
                let breath = noise_gain(curves.at(&curves.breathiness, i as f64));
                *v = (breath * (wave[i] - h[i]) as f64 + voiced[i] as f64) as f32;
            }
        } else if !curves.is_default() {
            // Equal gains: scale the whole signal instead of separating.
            for (i, v) in x.iter_mut().enumerate() {
                *v = (*v as f64 * noise_gain(curves.at(&curves.breathiness, i as f64))) as f32;
            }
        }

        let mut scale = 1.0;
        let wave_max = max_abs_f32(&x) as f32;
        if wave_max >= 0.5 {
            let s = 0.5f32 / wave_max;
            x.iter_mut().for_each(|v| *v *= s);
            scale = s as f64;
        }

        let analyzer = MelSpectrogram {
            sample_rate: config.sample_rate,
            nfft: config.n_fft,
            win_size: config.win_size,
            hop_length: config.origin_hop_size,
            fmin: config.mel_fmin,
            fmax: config.mel_fmax,
            n_mels: config.n_mels,
        };
        let shifts: Vec<f64> = curves.gender.iter().map(|g| -0.12 * g.clamp(-100.0, 100.0)).collect();
        let mut mel = analyzer.compute_per_frame(&x, &shifts)?;
        log_compress(&mut mel);
        Ok(Self { mel, scale })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::super::mel::mel_frequencies;
    use super::*;

    fn sine(n: usize, amplitude: f64) -> Vec<f32> {
        (0..n).map(|i| (amplitude * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 44100.0).sin()) as f32).collect()
    }

    fn analyzer() -> MelSpectrogram {
        MelSpectrogram { sample_rate: 44100, nfft: 2048, win_size: 2048, hop_length: 128, fmin: 40.0, fmax: 16000.0, n_mels: 128 }
    }

    fn mel(x: &[f32]) -> Vec<Vec<f32>> {
        let mut mel = analyzer().compute(x, 0.0);
        log_compress(&mut mel);
        mel
    }

    fn source_f0(x: &[f32]) -> impl FnOnce() -> anyhow::Result<Vec<f64>> {
        let frames = x.len() / rd_tension::HOP + 2;
        move || Ok(vec![220.0; frames])
    }

    fn constant(x: &[f32], breathiness: f64, voicing: f64, tension: f64, gender: f64) -> SourceCurves {
        SourceCurves::constant(MelSpectrogram::frame_count(x.len(), 128), breathiness, voicing, tension, 128, gender, 60.0)
    }

    fn half(s: &[f32]) -> anyhow::Result<Vec<f32>> {
        Ok(s.iter().map(|v| v * 0.5).collect())
    }

    fn unneeded(_: &[f32]) -> anyhow::Result<Vec<f32>> {
        panic!("not needed")
    }

    fn assert_mel_eq(expected: &[Vec<f32>], actual: &[Vec<f32>]) {
        assert_eq!(expected.len(), actual.len());
        let max_error = expected.iter().flatten().zip(actual.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(max_error < 1e-4, "max error {max_error}");
    }

    #[test]
    fn separation_runs_only_when_the_gains_differ_or_there_is_tension() {
        let cases = [
            (0.0, 100.0, 0.0, false),
            (-50.0, 50.0, 0.0, false),
            (50.0, 100.0, 0.0, true),
            (0.0, 50.0, 0.0, true),
            (-100.0, 100.0, 0.0, true),
            (0.0, 100.0, 20.0, true),
        ];
        for (breathiness, voicing, tension, expected) in cases {
            let x = sine(4410, 0.3);
            let curves = constant(&x, breathiness, voicing, tension, 0.0);
            let called = Cell::new(false);

            Features::generate(
                &x,
                &curves,
                &HifiSamplerConfig::default(),
                |s| {
                    called.set(true);
                    half(s)
                },
                source_f0(&x),
            )
            .unwrap();

            assert_eq!(curves.needs_separation(), expected);
            assert_eq!(called.get(), expected, "{breathiness} {voicing} {tension}");
        }
    }

    #[test]
    fn default_curves_analyze_the_source_unscaled() {
        let x = sine(44100, 0.3);

        let f = Features::generate(&x, &constant(&x, 0.0, 100.0, 0.0, 0.0), &HifiSamplerConfig::default(), unneeded, source_f0(&x)).unwrap();

        assert_eq!(f.scale, 1.0);
        assert_eq!(f.mel.len(), MelSpectrogram::frame_count(x.len(), 128));
        assert_mel_eq(&mel(&x), &f.mel);
    }

    #[test]
    fn breathiness_and_voicing_scale_the_noise_and_harmonic_parts() {
        let x = sine(44100, 0.3);
        let quiet: Vec<f32> = x.iter().map(|v| v * 0.5).collect();
        let loud = sine(44100, 0.6);

        let harmonic_only = Features::generate(&x, &constant(&x, -100.0, 100.0, 0.0, 0.0), &HifiSamplerConfig::default(), half, source_f0(&x)).unwrap();
        let rescaled = Features::generate(&loud, &constant(&loud, 100.0, 50.0, 0.0, 0.0), &HifiSamplerConfig::default(), half, source_f0(&loud)).unwrap();

        assert_mel_eq(&mel(&quiet), &harmonic_only.mel);
        assert!((rescaled.scale - 0.5 / (0.6 * 1.75)).abs() < 1e-4);
    }

    #[test]
    fn curves_vary_along_the_source() {
        let x = sine(44100, 0.3);
        let frames = MelSpectrogram::frame_count(x.len(), 128);
        let mut curves = constant(&x, 0.0, 100.0, 0.0, 0.0);
        curves.breathiness = (0..frames).map(|m| if m < frames / 2 { -100.0 } else { 0.0 }).collect();

        let f = Features::generate(&x, &curves, &HifiSamplerConfig::default(), half, source_f0(&x)).unwrap();

        let quiet = mel(&x.iter().map(|v| v * 0.5).collect::<Vec<_>>());
        let loud = mel(&x);
        let (q, l) = (frames / 4, frames * 3 / 4);
        assert!((quiet[q][10] - f.mel[q][10]).abs() < 1e-3);
        assert!((loud[l][10] - f.mel[l][10]).abs() < 1e-3);
    }

    #[test]
    fn a_loud_source_is_scaled_to_half_peak() {
        let x = sine(44100, 0.8);

        let f = Features::generate(&x, &constant(&x, 0.0, 100.0, 0.0, 0.0), &HifiSamplerConfig::default(), unneeded, source_f0(&x)).unwrap();

        assert!((f.scale - 0.5 / 0.8).abs() < 1e-4);
    }

    #[test]
    fn a_gender_curve_analyzes_each_frame_at_its_shift() {
        let x = sine(22050, 0.3);
        let frames = MelSpectrogram::frame_count(x.len(), 128);
        let shifts: Vec<f64> = (0..frames).map(|m| ((m % 3) as f64 - 1.0) * 1.5).collect();

        let varying = analyzer().compute_per_frame(&x, &shifts).unwrap();

        for shift in [-1.5, 0.0, 1.5] {
            let constant = analyzer().compute(&x, shift);
            for m in (0..frames).filter(|&m| shifts[m] == shift) {
                assert_eq!(constant[m], varying[m]);
            }
        }
        assert_eq!(analyzer().compute(&x, 0.5), analyzer().compute_per_frame(&x, &vec![0.5; frames]).unwrap());
    }

    #[test]
    fn a_gender_curve_moves_formants_as_worldline() {
        let x: Vec<f32> = (0..44100).map(|i| (0.3 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 44100.0).sin()) as f32).collect();
        for (gender, expected_hz) in [(0.0, 1000.0), (100.0, 500.0), (-100.0, 2000.0), (50.0, 707.0)] {
            let f = Features::generate(&x, &constant(&x, 0.0, 100.0, 0.0, gender), &HifiSamplerConfig::default(), unneeded, source_f0(&x)).unwrap();

            let row = &f.mel[f.mel.len() / 2];
            let peak = (0..row.len()).max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap();
            let peak_hz = mel_frequencies(130, 40.0, 16000.0)[peak + 1];
            let cents = 1200.0 * (peak_hz / expected_hz).log2();
            assert!((-60.0..=60.0).contains(&cents), "gender {gender}: {peak_hz} Hz");
        }
    }
}
