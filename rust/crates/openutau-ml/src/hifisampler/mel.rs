// Ported from hifisampler's util/wav2mel.py (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.
// util/wav2mel.py is itself from openvpi/SingingVocoders (MIT); the mel basis follows
// librosa.filters.mel (ISC).

//! util/wav2mel.py PitchAdjustableMelSpectrogram (C# `HifiMelSpectrogram.cs`): a magnitude mel
//! spectrogram whose FFT and window are scaled by a key shift, resized back to the unshifted bin
//! count, so the formants move by key_shift semitones.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rayon::prelude::*;

use super::dsp::{hann_window, reflect_index, reflect_pad, stft_magnitude, Complex64, RealDft};

pub struct MelSpectrogram {
    pub sample_rate: i32,
    pub nfft: usize,
    pub win_size: usize,
    pub hop_length: usize,
    pub fmin: f64,
    pub fmax: f64,
    pub n_mels: usize,
}

fn shifted_size(size: usize, key_shift: f64) -> usize {
    (size as f64 * 2f64.powf(key_shift / 12.0)).round_ties_even() as usize
}

impl MelSpectrogram {
    /// The frames [`MelSpectrogram::compute`] returns for `n` samples, whatever the key shift (the
    /// window always equals the FFT length, and the padding is window minus hop).
    pub fn frame_count(n: usize, hop: usize) -> usize {
        if n < hop { 0 } else { 1 + (n - hop) / hop }
    }

    fn project(&self, basis: &[Vec<f32>], magnitudes: impl Fn(usize) -> f64, bins: usize) -> Vec<f32> {
        basis
            .iter()
            .map(|weights| (0..bins.min(self.nfft / 2 + 1)).map(|k| weights[k] as f64 * magnitudes(k)).sum::<f64>() as f32)
            .collect()
    }

    /// The mel magnitudes (before log) of `y`, [frame][mel]. hifisampler's speed is always 1.
    pub fn compute(&self, y: &[f32], key_shift: f64) -> Vec<Vec<f32>> {
        let nfft_new = shifted_size(self.nfft, key_shift);
        let win_size_new = shifted_size(self.win_size, key_shift);
        let hop = self.hop_length;
        let x: Vec<f64> = y.iter().map(|&v| v as f64).collect();
        let padded = reflect_pad(&x, (win_size_new - hop) / 2, (win_size_new - hop + 1) / 2);
        let spec = stft_magnitude(&padded, nfft_new, hop, &hann_window(win_size_new));
        let bin_scale = if key_shift != 0.0 { self.win_size as f64 / win_size_new as f64 } else { 1.0 };
        let basis = mel_basis(self.sample_rate, self.nfft, self.n_mels, self.fmin, self.fmax);
        spec.par_iter().map(|row| self.project(&basis, |k| row[k] as f64 * bin_scale, row.len())).collect()
    }

    /// [`MelSpectrogram::compute`] with a key shift per frame (a gender curve): each frame takes
    /// its own FFT size and window, centered where every size centers it. A constant shift is
    /// exactly the single-shift analysis.
    pub fn compute_per_frame(&self, y: &[f32], key_shifts: &[f64]) -> anyhow::Result<Vec<Vec<f32>>> {
        let hop = self.hop_length;
        let frames = Self::frame_count(y.len(), hop);
        anyhow::ensure!(key_shifts.len() == frames, "{} key shifts for {frames} frames.", key_shifts.len());
        if frames == 0 || key_shifts.iter().all(|&k| k == key_shifts[0]) {
            return Ok(self.compute(y, if frames == 0 { 0.0 } else { key_shifts[0] }));
        }
        let x: Vec<f64> = y.iter().map(|&v| v as f64).collect();
        let basis = mel_basis(self.sample_rate, self.nfft, self.n_mels, self.fmin, self.fmax);
        Ok((0..frames)
            .into_par_iter()
            .map_init(HashMap::<(usize, usize), FrameScratch>::new, |scratches, m| {
                let key_shift = key_shifts[m];
                let nfft_new = shifted_size(self.nfft, key_shift);
                let win_size_new = shifted_size(self.win_size, key_shift);
                let s = scratches.entry((nfft_new, win_size_new)).or_insert_with(|| FrameScratch::new(nfft_new, win_size_new));
                // Frame m of the reflect-padded signal, in the unpadded signal's samples.
                let start = m as i64 * hop as i64 - ((win_size_new - hop) / 2) as i64;
                for i in 0..nfft_new {
                    let j = start + i as i64;
                    let sample = if j >= 0 && (j as usize) < x.len() { x[j as usize] } else { x[reflect_index(j, x.len())] };
                    s.frame[i] = sample * s.window[i];
                }
                s.dft.forward(&s.frame, &mut s.bins);
                let bin_scale = if key_shift != 0.0 { self.win_size as f64 / win_size_new as f64 } else { 1.0 };
                let bins = &s.bins;
                self.project(&basis, |k| bins[k].norm() as f32 as f64 * bin_scale, bins.len())
            })
            .collect())
    }
}

struct FrameScratch {
    dft: RealDft,
    window: Vec<f64>,
    frame: Vec<f64>,
    bins: Vec<Complex64>,
}

impl FrameScratch {
    fn new(nfft: usize, win_size: usize) -> Self {
        // torch centers a shorter window in the frame.
        let mut window = vec![0.0; nfft];
        let left = (nfft - win_size) / 2;
        window[left..left + win_size].copy_from_slice(&hann_window(win_size));
        Self { dft: RealDft::new(nfft), window, frame: vec![0.0; nfft], bins: vec![Complex64::default(); nfft / 2 + 1] }
    }
}

/// util/audio.py dynamic_range_compression_torch, clip_val 1e-9 (the one resampler.py imports).
pub fn log_compress(mel: &mut [Vec<f32>]) {
    for v in mel.iter_mut().flatten() {
        *v = (v.max(1e-9) as f64).ln() as f32;
    }
}

type BasisKey = (i32, usize, usize, u64, u64);

static BASIS_CACHE: Lazy<Mutex<HashMap<BasisKey, Arc<Vec<Vec<f32>>>>>> = Lazy::new(Default::default);

/// librosa.filters.mel(htk=False, norm="slaney") as [mel][fft bin], cached per configuration.
pub fn mel_basis(sample_rate: i32, nfft: usize, n_mels: usize, fmin: f64, fmax: f64) -> Arc<Vec<Vec<f32>>> {
    let key = (sample_rate, nfft, n_mels, fmin.to_bits(), fmax.to_bits());
    BASIS_CACHE.lock().entry(key).or_insert_with(|| Arc::new(create_mel_basis(sample_rate, nfft, n_mels, fmin, fmax))).clone()
}

pub fn create_mel_basis(sample_rate: i32, nfft: usize, n_mels: usize, fmin: f64, fmax: f64) -> Vec<Vec<f32>> {
    let bins = nfft / 2 + 1;
    // np.fft.rfftfreq(n_fft, 1 / sr), in its operation order.
    let bin_hz = 1.0 / (nfft as f64 * (1.0 / sample_rate as f64));
    let fft_freqs: Vec<f64> = (0..bins).map(|k| k as f64 * bin_hz).collect();
    let mel_f = mel_frequencies(n_mels + 2, fmin, fmax);
    (0..n_mels)
        .map(|i| {
            let fdiff_lower = mel_f[i + 1] - mel_f[i];
            let fdiff_upper = mel_f[i + 2] - mel_f[i + 1];
            let enorm = 2.0 / (mel_f[i + 2] - mel_f[i]);
            fft_freqs
                .iter()
                .map(|&f| {
                    let lower = -(mel_f[i] - f) / fdiff_lower;
                    let upper = (mel_f[i + 2] - f) / fdiff_upper;
                    // librosa stores the triangle in float32 before the slaney normalization.
                    let w = lower.min(upper).max(0.0) as f32;
                    (w as f64 * enorm) as f32
                })
                .collect()
        })
        .collect()
}

const F_SP: f64 = 200.0 / 3.0;
const MIN_LOG_HZ: f64 = 1000.0;
const MIN_LOG_MEL: f64 = MIN_LOG_HZ / F_SP;

fn log_step() -> f64 {
    6.4f64.ln() / 27.0
}

pub fn hz_to_mel(hz: f64) -> f64 {
    if hz >= MIN_LOG_HZ { MIN_LOG_MEL + (hz / MIN_LOG_HZ).ln() / log_step() } else { hz / F_SP }
}

pub fn mel_to_hz(mel: f64) -> f64 {
    if mel >= MIN_LOG_MEL { MIN_LOG_HZ * (log_step() * (mel - MIN_LOG_MEL)).exp() } else { F_SP * mel }
}

/// librosa.mel_frequencies: `n` mel-spaced frequencies from `fmin` to `fmax` (np.linspace).
pub fn mel_frequencies(n: usize, fmin: f64, fmax: f64) -> Vec<f64> {
    let (min_mel, max_mel) = (hz_to_mel(fmin), hz_to_mel(fmax));
    let step = (max_mel - min_mel) / (n - 1) as f64;
    (0..n).map(|i| mel_to_hz(if i == n - 1 { max_mel } else { min_mel + i as f64 * step })).collect()
}
