// Ported from hifisampler's util/growl.py (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.

//! util/growl.py (C# `HifiGrowl.cs`): the band above `freq_low` is pitch-modulated by a square
//! LFO (time-warped by the integrated pitch ratio, with the drift high-passed away), RMS-matched,
//! and added back to the band below.

use super::dsp::{butter_highpass_sos, sos_filter};

const MAX_VIBRATO_CENTS: f64 = 100.0;
const HP_CUTOFF_HZ: f64 = 20.0;
const MIN_NYQ_FRAC: f64 = 0.01;
pub const DEFAULT_FREQ_LOW: f64 = 400.0;

/// `strength_at` gives the strength at each sample: a growl curve, or a constant for the HG flag.
pub fn apply(audio: &[f32], sample_rate: i32, frequency: f64, strength_at: impl Fn(usize) -> f64, freq_low: f64) -> Vec<f32> {
    if frequency <= 0.0 || (0..audio.len()).all(|i| strength_at(i) == 0.0) {
        return audio.to_vec();
    }
    let x: Vec<f64> = audio.iter().map(|&v| v as f64).collect();
    let nyquist = sample_rate as f64 / 2.0;
    let norm = (freq_low / nyquist).clamp(MIN_NYQ_FRAC, 0.99);
    let band = sos_filter(&butter_highpass_sos(4, norm), &x);
    let modulated = modulate_pitch(&band, sample_rate, &square_lfo(x.len(), sample_rate, frequency), strength_at);
    (0..x.len()).map(|i| ((x[i] - band[i]) + modulated[i]) as f32).collect()
}

/// scipy.signal.square(2 pi f t), duty 0.5.
fn square_lfo(n: usize, sample_rate: i32, frequency: f64) -> Vec<f64> {
    let w = 2.0 * std::f64::consts::PI * frequency;
    (0..n)
        .map(|i| {
            let phase = w * (i as f64 / sample_rate as f64);
            if phase % (2.0 * std::f64::consts::PI) < std::f64::consts::PI { 1.0 } else { -1.0 }
        })
        .collect()
}

fn modulate_pitch(band: &[f64], sample_rate: i32, lfo: &[f64], strength_at: impl Fn(usize) -> f64) -> Vec<f64> {
    let n = band.len();
    if n == 0 {
        return Vec::new();
    }
    let ratio: Vec<f64> = (0..n).map(|i| 2f64.powf(lfo[i] * strength_at(i) * MAX_VIBRATO_CENTS / 1200.0)).collect();
    let ratio_mean = ratio.iter().sum::<f64>() / n as f64;
    let mut cumulative = 0.0;
    let mut drift: Vec<f64> = (0..n)
        .map(|i| {
            cumulative += ratio[i];
            (cumulative - ratio[0]) - i as f64 * ratio_mean
        })
        .collect();
    if n > 100 {
        drift = sos_filter(&butter_highpass_sos(2, HP_CUTOFF_HZ / (sample_rate as f64 / 2.0)), &drift);
    }
    let mut modulated: Vec<f64> = (0..n)
        .map(|i| {
            let index = (i as f64 + drift[i]).clamp(0.0, (n - 1) as f64);
            let i0 = (index.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            band[i0] + (band[i1] - band[i0]) * (index - i0 as f64)
        })
        .collect();
    let rms = |v: &[f64]| (v.iter().map(|x| x * x).sum::<f64>() / n as f64).sqrt();
    let (rms_original, rms_modulated) = (rms(band), rms(&modulated));
    if rms_modulated > 1e-10 {
        let gain = rms_original / rms_modulated;
        modulated.iter_mut().for_each(|v| *v *= gain);
    }
    modulated
}

#[cfg(test)]
mod tests {
    use super::super::dsp::tests::noise;
    use super::*;

    #[test]
    fn zero_strength_is_identity_and_any_strength_changes_the_audio() {
        let x: Vec<f32> = noise(4410, 3).into_iter().map(|v| v as f32).collect();

        let unchanged = apply(&x, 44100, 80.0, |_| 0.0, DEFAULT_FREQ_LOW);
        let growled = apply(&x, 44100, 80.0, |_| 0.5, DEFAULT_FREQ_LOW);

        assert_eq!(unchanged, x);
        assert_eq!(growled.len(), x.len());
        assert_ne!(growled, x);
    }
}
