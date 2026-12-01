//! worldline/model/continuous_noise.cpp: continuous noise for Worldline-R1.1, white noise
//! shaped frame by frame by STFT overlap-add in place of WORLD's per-pulse noise.
//!
//! Spectra here are windowed periodograms on one grid: frame i centered at `i * hop`,
//! symmetric Hann of `2 * hop` samples, zero-padded to `fft_size`, stored row-major as
//! `num_frames x (fft_size / 2 + 1)`.

use crate::world::fft::{Complex, RealFft};

const PI: f64 = std::f64::consts::PI;

/// `std::mt19937_64`, so that a seed gives the noise the C++ build gives.
pub struct Mt19937_64 {
    state: [u64; 312],
    index: usize,
}

impl Mt19937_64 {
    pub fn new(seed: u64) -> Self {
        let mut state = [0u64; 312];
        state[0] = seed;
        for i in 1..312 {
            let previous = state[i - 1];
            state[i] = 6364136223846793005u64
                .wrapping_mul(previous ^ (previous >> 62))
                .wrapping_add(i as u64);
        }
        Self { state, index: 312 }
    }

    fn twist(&mut self) {
        const UPPER: u64 = 0xFFFF_FFFF_8000_0000;
        const LOWER: u64 = 0x7FFF_FFFF;
        for i in 0..312 {
            let x = (self.state[i] & UPPER) | (self.state[(i + 1) % 312] & LOWER);
            let mut next = x >> 1;
            if x & 1 != 0 {
                next ^= 0xB502_6F5A_A966_19E9;
            }
            self.state[i] = self.state[(i + 156) % 312] ^ next;
        }
        self.index = 0;
    }

    pub fn next_u64(&mut self) -> u64 {
        if self.index >= 312 {
            self.twist();
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= (y >> 29) & 0x5555_5555_5555_5555;
        y ^= (y << 17) & 0x71D6_7FFF_EDA6_0000;
        y ^= (y << 37) & 0xFFF7_EEE0_0000_0000;
        y ^= y >> 43;
        y
    }
}

fn window(hop: usize) -> Vec<f64> {
    let n = 2 * hop;
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (n as f64 - 1.0)).cos())
        .collect()
}

/// Sum of the squared analysis window. WORLD's noise with spectrum S has per-sample
/// variance S, so its periodogram is `S * window_power(hop)`.
pub fn window_power(hop: usize) -> f64 {
    let mut sum = 0.0;
    for v in window(hop) {
        sum += v * v;
    }
    sum
}

/// Forward and inverse real FFTs of one size on shared buffers.
struct FrameFft {
    plan: RealFft,
    time: Vec<f64>,
    spectrum: Vec<Complex>,
}

impl FrameFft {
    fn new(n: usize) -> Self {
        Self {
            plan: RealFft::new(n),
            time: vec![0.0; n],
            spectrum: vec![[0.0; 2]; n / 2 + 1],
        }
    }

    fn forward(&mut self) {
        self.plan.forward(&self.time, &mut self.spectrum);
    }

    /// Unnormalized, as FFTW: the caller divides by n.
    fn inverse(&mut self) {
        self.plan.backward(&self.spectrum, &mut self.time);
    }

    /// Frame i's windowed samples of y into the middle of the zeroed time buffer.
    fn load_frame(&mut self, y: &[f64], i: usize, hop: usize, w: &[f64]) {
        let nwin = w.len() as isize;
        let start = self.time.len() as isize / 2 - nwin / 2;
        let lo = (i * hop) as isize - nwin / 2;
        self.time.fill(0.0);
        for j in 0..nwin {
            let t = lo + j;
            if t >= 0 && (t as usize) < y.len() {
                self.time[(start + j) as usize] = y[t as usize] * w[j as usize];
            }
        }
    }
}

pub fn stft_power(y: &[f64], hop: usize, num_frames: usize, fft_size: usize) -> Vec<f64> {
    let w = window(hop);
    let bins = fft_size / 2 + 1;
    let mut power = vec![0.0; num_frames * bins];
    let mut fft = FrameFft::new(fft_size);
    for i in 0..num_frames {
        fft.load_frame(y, i, hop, &w);
        fft.forward();
        let row = &mut power[i * bins..(i + 1) * bins];
        for (p, s) in row.iter_mut().zip(&fft.spectrum) {
            *p = s[0] * s[0] + s[1] * s[1];
        }
    }
    power
}

/// In-place moving average over `width` bins in each row of `bins`, edges replicated.
pub fn smooth_freq(power: &mut [f64], bins: usize, width: usize) {
    let mut row = Vec::new();
    smooth_freq_with(power, bins, width, &mut row);
}

fn smooth_freq_with(power: &mut [f64], bins: usize, width: usize, row: &mut Vec<f64>) {
    if width <= 1 || bins == 0 {
        return;
    }
    let pad = width / 2;
    let row_len = bins + 2 * pad;
    row.resize(row_len, 0.0);
    for p in power.chunks_exact_mut(bins) {
        for (k, r) in row.iter_mut().enumerate() {
            *r = p[(k as isize - pad as isize).clamp(0, bins as isize - 1) as usize];
        }
        let mut sum = 0.0;
        for r in &row[..width] {
            sum += *r;
        }
        for k in 0..bins {
            p[k] = sum / width as f64;
            if k + width < row_len {
                sum += row[k + width] - row[k];
            }
        }
    }
}

/// Scales y so its total periodogram power over the target's loudest quarter of entries
/// matches the target's; corrects the constant level change from the second window and the
/// overlap-add.
fn relevel(y: &mut [f64], target: &[f64], num_frames: usize, hop: usize, fft_size: usize) {
    let bins = fft_size / 2 + 1;
    let count = num_frames * bins;
    if count == 0 {
        return;
    }
    let mut sorted = target[..count].to_vec();
    let q = (0.75 * (count - 1) as f64) as usize;
    let (_, threshold, _) = sorted.select_nth_unstable_by(q, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    let threshold = *threshold;
    let got = stft_power(y, hop, num_frames, fft_size);
    let mut want = 0.0;
    let mut have = 0.0;
    for i in 0..count {
        if target[i] >= threshold {
            want += target[i];
            have += got[i];
        }
    }
    if want > 0.0 && have > 0.0 {
        let gain = (want / have).sqrt();
        for v in y {
            *v *= gain;
        }
    }
}

/// Noise of `length` samples whose periodogram at frame i matches target row i. Each frame's
/// filter divides out the excitation's own spectrum, as `measured^alpha * expected^(1 - alpha)`
/// with the measured periodogram smoothed over 3 bins: alpha = 1 flattens the noise's natural
/// frame-to-frame fluctuation onto the target, alpha = 0 keeps it (as WORLD's noise does).
/// The same seed gives the same noise.
pub fn continuous_noise(
    target: &[f64],
    num_frames: usize,
    hop: usize,
    length: usize,
    alpha: &[f64],
    seed: u64,
    fft_size: usize,
) -> Vec<f64> {
    let bins = fft_size / 2 + 1;
    let w = window(hop);
    let expected = window_power(hop);
    let log_expected = expected.ln();

    // Box-Muller on a fixed engine, so the noise does not depend on a library's normal
    // distribution.
    let mut engine = Mt19937_64::new(seed);
    let mut uniform = || ((engine.next_u64() >> 11) as f64 + 0.5) * (1.0 / 9007199254740992.0);
    let mut excitation = vec![0.0; length];
    let mut i = 0;
    while i < length {
        let r = (-2.0 * uniform().ln()).sqrt();
        let theta = 2.0 * PI * uniform();
        excitation[i] = r * theta.cos();
        if i + 1 < length {
            excitation[i + 1] = r * theta.sin();
        }
        i += 2;
    }

    const FADE: usize = 16;
    let mut fade = vec![1.0; fft_size];
    for j in 0..FADE {
        fade[j] = j as f64 / FADE as f64;
        fade[fft_size - 1 - j] = 1.0 - (FADE - 1 - j) as f64 / FADE as f64;
    }

    // Buffer index j of frame i is sample i * hop - fft_size / 2 + j; the overlap-add buffer
    // is offset by fft_size / 2.
    let mut ola = vec![0.0; length + fft_size];
    let mut measured = vec![0.0; bins];
    let mut smoothing_row = Vec::new();
    let mut fft = FrameFft::new(fft_size);
    for i in 0..num_frames {
        fft.load_frame(&excitation, i, hop, &w);
        fft.forward();
        for (m, s) in measured.iter_mut().zip(&fft.spectrum) {
            *m = s[0] * s[0] + s[1] * s[1];
        }
        smooth_freq_with(&mut measured, bins, 3, &mut smoothing_row);
        let a = alpha[i];
        let t = &target[i * bins..(i + 1) * bins];
        for k in 0..bins {
            let reference = if a >= 1.0 {
                measured[k] + 1e-12
            } else if a <= 0.0 {
                expected
            } else {
                (a * (measured[k] + 1e-12).ln() + (1.0 - a) * log_expected).exp()
            };
            let g = (t[k] / (reference + 1e-12)).sqrt();
            fft.spectrum[k][0] *= g;
            fft.spectrum[k][1] *= g;
        }
        fft.spectrum[0][1] = 0.0;
        fft.spectrum[bins - 1][1] = 0.0;
        fft.inverse();
        let lo = i * hop;
        if lo >= ola.len() {
            break;
        }
        let count = fft_size.min(ola.len() - lo);
        for j in 0..count {
            ola[lo + j] += fft.time[j] / fft_size as f64 * fade[j];
        }
    }
    let mut y = ola[fft_size / 2..fft_size / 2 + length].to_vec();
    relevel(&mut y, target, num_frames, hop, fft_size);
    y
}
