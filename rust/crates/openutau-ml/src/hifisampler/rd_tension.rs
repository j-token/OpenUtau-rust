//! Tension as Rd on the harmonic part (C# `HifiRdTension.cs`), in place of hifisampler's spectral
//! tilt: Rd per frame fitted to the STFT's harmonic peaks at the source f0, and each frame
//! reshaped by the gains of moving it, on the harmonics of the note's pitch at that frame. No
//! renormalization: the first harmonic keeps its level.

use openutau_worldline::glottal;

use super::dsp::{hann_window, istft, stft_spectrum, Complex64};

pub const N_FFT: usize = 2048;
/// The frame hop, also the hop of the source f0 it takes.
pub const HOP: usize = 256;

/// `x` is the harmonic part (any gain; Rd is fitted relative to the first harmonic), `source_f0`
/// its f0 (Hz, 0 unvoiced) on frames of [`HOP`] samples. `tension_at` (-100..100) and
/// `target_f0_at` (Hz) are read at a sample.
pub fn apply(
    x: &[f32],
    source_f0: &[f64],
    sample_rate: i32,
    tension_at: impl Fn(f64) -> f64,
    target_f0_at: impl Fn(f64) -> f64,
) -> Vec<f32> {
    // Zero-padded to whole frames, so the inverse covers every sample.
    let mut signal = vec![0.0f64; x.len().div_ceil(HOP) * HOP];
    for (s, &v) in signal.iter_mut().zip(x) {
        *s = v as f64;
    }
    let window = hann_window(N_FFT);
    let mut spec = stft_spectrum(&signal, N_FFT, HOP, &window);
    let bin_hz = sample_rate as f64 / N_FFT as f64;
    let frames = spec.len();

    let mut rd = vec![0.0f64; frames];
    let mut voiced = vec![false; frames];
    for m in 0..frames {
        let f0 = source_f0.get(m).copied().unwrap_or(0.0);
        if f0 <= 0.0 {
            continue;
        }
        let amplitudes = harmonic_peaks(&spec[m], f0, bin_hz, (glottal::MAX_FIT_HZ / f0) as usize);
        if amplitudes.len() < 2 {
            continue;
        }
        rd[m] = glottal::fit(&amplitudes, f0);
        voiced[m] = true;
    }
    let rd = glottal::smooth(&rd, &voiced, ((0.02 * sample_rate as f64 / HOP as f64).round_ties_even() as usize).max(1));

    for m in 0..frames {
        if !voiced[m] {
            continue;
        }
        let tension = tension_at((m * HOP) as f64);
        if tension.abs() < 1e-9 {
            continue;
        }
        let f0 = target_f0_at((m * HOP) as f64);
        let gains = glottal::gains(rd[m], glottal::tense_rd(rd[m], tension), f0, (sample_rate as f64 / 2.0 / f0) as usize);
        for (k, bin) in spec[m].iter_mut().enumerate() {
            *bin *= glottal::gain_at(&gains, f0, k as f64 * bin_hz);
        }
    }

    let y = istft(&spec, N_FFT, HOP, &window);
    (0..x.len()).map(|i| y.get(i).copied().unwrap_or(0.0) as f32).collect()
}

/// The magnitude peak near each harmonic of `f0`, interpolated on a parabola of log magnitudes.
fn harmonic_peaks(frame: &[Complex64], f0: f64, bin_hz: f64, n: usize) -> Vec<f64> {
    let half_width = 0.3 * f0 / bin_hz;
    let mut peaks = Vec::with_capacity(n);
    for k in 1..=n {
        let center = k as f64 * f0 / bin_hz;
        let lo = (center - half_width).max(1.0) as usize;
        let hi = (center + half_width).min((frame.len() - 2) as f64) as usize;
        if hi < lo {
            break;
        }
        let best = (lo..=hi).fold(lo, |best, b| if frame[b].norm() > frame[best].norm() { b } else { best });
        let a = (frame[best - 1].norm() + 1e-12).ln();
        let c = (frame[best].norm() + 1e-12).ln();
        let d = (frame[best + 1].norm() + 1e-12).ln();
        let curvature = a - 2.0 * c + d;
        let p = if curvature < 0.0 { 0.5 * (a - d) / curvature } else { 0.0 };
        peaks.push((c - 0.25 * (a - d) * p).exp());
    }
    peaks
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: i32 = 44100;
    const F0: f64 = 220.0;
    const HARMONICS: usize = 40;

    /// Harmonics of F0 shaped as an Rd 1 glottal flow through the lips, steady for 1 s.
    fn signal() -> Vec<f32> {
        let shape = glottal::flow_shape(1.0, F0, HARMONICS);
        (0..FS as usize)
            .map(|i| {
                let t = i as f64 / FS as f64;
                (1..=HARMONICS)
                    .map(|k| 0.05 * shape[k - 1] * glottal::lip_gain(k as f64 * F0) * (2.0 * std::f64::consts::PI * k as f64 * F0 * t).cos())
                    .sum::<f64>() as f32
            })
            .collect()
    }

    fn source_f0() -> Vec<f64> {
        vec![F0; FS as usize / HOP + 2]
    }

    /// Amplitude at `hz` over the middle half (a single-bin DFT).
    fn amplitude(x: &[f32], hz: f64) -> f64 {
        let (a, n) = (x.len() / 4, x.len() / 2);
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate().skip(a).take(n) {
            let w = 2.0 * std::f64::consts::PI * hz * i as f64 / FS as f64;
            re += v as f64 * w.cos();
            im -= v as f64 * w.sin();
        }
        2.0 * (re * re + im * im).sqrt() / n as f64
    }

    fn db(ratio: f64) -> f64 {
        20.0 * ratio.log10()
    }

    #[test]
    fn zero_tension_keeps_the_signal() {
        let x = signal();

        let y = apply(&x, &source_f0(), FS, |_| 0.0, |_| F0);

        let max_error = x.iter().zip(&y).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(max_error < 1e-5, "max error {max_error}");
    }

    #[test]
    fn tension_moves_rd_on_the_source_harmonics() {
        let x = signal();

        let y = apply(&x, &source_f0(), FS, |_| 100.0, |_| F0);

        let expected = glottal::gains(1.0, 0.5, F0, HARMONICS);
        assert!(db(amplitude(&y, F0) / amplitude(&x, F0)).abs() <= 0.5);
        for k in [3usize, 8, 15] {
            let measured = db(amplitude(&y, k as f64 * F0) / amplitude(&x, k as f64 * F0));
            assert!((measured - db(expected[k - 1])).abs() <= 1.0, "harmonic {k}");
        }
    }

    #[test]
    fn gains_follow_the_target_pitch() {
        let x = signal();
        let target = 2.0 * F0;

        let y = apply(&x, &source_f0(), FS, |_| 100.0, |_| target);

        let expected = glottal::gains(1.0, 0.5, target, HARMONICS / 2);
        assert!(db(amplitude(&y, target) / amplitude(&x, target)).abs() <= 0.5);
        for k in [2usize, 5] {
            let measured = db(amplitude(&y, k as f64 * target) / amplitude(&x, k as f64 * target));
            assert!((measured - db(expected[k - 1])).abs() <= 1.0, "harmonic {k}");
        }
    }
}
