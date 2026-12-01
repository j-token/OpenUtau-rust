//! The numpy / torch / scipy subset hifisampler uses (C# `Classic/Hifisampler/HifiDsp.cs`). FFTs
//! of any length go through realfft, which replaces the C#'s FftFlat and its Bluestein transform
//! for the gender-shifted lengths; results agree to rounding.

use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rayon::prelude::*;
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

pub type Complex64 = Complex<f64>;

static PLANNER: Lazy<Mutex<RealFftPlanner<f64>>> = Lazy::new(|| Mutex::new(RealFftPlanner::new()));

fn forward_plan(n: usize) -> Arc<dyn RealToComplex<f64>> {
    PLANNER.lock().plan_fft_forward(n)
}

fn inverse_plan(n: usize) -> Arc<dyn ComplexToReal<f64>> {
    PLANNER.lock().plan_fft_inverse(n)
}

/// Forward real DFT of any length, numpy's sign convention: n/2+1 bins. One per thread.
pub struct RealDft {
    plan: Arc<dyn RealToComplex<f64>>,
    input: Vec<f64>,
}

impl RealDft {
    pub fn new(length: usize) -> Self {
        Self { plan: forward_plan(length), input: vec![0.0; length] }
    }

    pub fn forward(&mut self, frame: &[f64], bins: &mut [Complex64]) {
        self.input.copy_from_slice(frame);
        self.plan.process(&mut self.input, bins).expect("buffer sizes match the plan");
    }
}

pub fn hann_window(length: usize) -> Vec<f64> {
    crate::analysis::hnsep::periodic_hann(length)
}

fn pad_window(window: &[f64], nfft: usize) -> Vec<f64> {
    assert!(window.len() <= nfft, "Window length {} exceeds n_fft {nfft}.", window.len());
    let mut padded = vec![0.0; nfft];
    let left = (nfft - window.len()) / 2;
    padded[left..left + window.len()].copy_from_slice(window);
    padded
}

/// torch.stft(center=False) magnitude: frames of `nfft` samples every `hop`, the window (no longer
/// than `nfft`) centered in the frame as torch pads it. Returns [frame][bin].
pub fn stft_magnitude(x: &[f64], nfft: usize, hop: usize, window: &[f64]) -> Vec<Vec<f32>> {
    let bins = nfft / 2 + 1;
    let frames = if x.len() < nfft { 0 } else { 1 + (x.len() - nfft) / hop };
    let window = pad_window(window, nfft);
    (0..frames)
        .into_par_iter()
        .map_init(
            || (RealDft::new(nfft), vec![0.0; nfft], vec![Complex64::default(); bins]),
            |(dft, frame, spectrum), m| {
                for i in 0..nfft {
                    frame[i] = x[m * hop + i] * window[i];
                }
                dft.forward(frame, spectrum);
                spectrum.iter().map(|c| c.norm() as f32).collect()
            },
        )
        .collect()
}

/// torch.stft(center=True, pad_mode="reflect") complex spectrum. Returns [frame][bin].
pub fn stft_spectrum(x: &[f64], nfft: usize, hop: usize, window: &[f64]) -> Vec<Vec<Complex64>> {
    let pad = nfft / 2;
    let padded = reflect_pad(x, pad, pad);
    let bins = nfft / 2 + 1;
    let frames = 1 + (padded.len() - nfft) / hop;
    let window = pad_window(window, nfft);
    (0..frames)
        .into_par_iter()
        .map_init(
            || (RealDft::new(nfft), vec![0.0; nfft]),
            |(dft, frame), m| {
                for i in 0..nfft {
                    frame[i] = padded[m * hop + i] * window[i];
                }
                let mut row = vec![Complex64::default(); bins];
                dft.forward(frame, &mut row);
                row
            },
        )
        .collect()
}

/// torch.istft(center=True) without a length: overlap-add divided by the summed squared window,
/// n_fft/2 trimmed from both ends, hop * (frames - 1) samples.
pub fn istft(spectrum: &[Vec<Complex64>], nfft: usize, hop: usize, window: &[f64]) -> Vec<f64> {
    let frames = spectrum.len();
    let bins = nfft / 2 + 1;
    let window = pad_window(window, nfft);
    let plan = inverse_plan(nfft);
    let mut frame_out = vec![0.0f64; frames * nfft];
    frame_out.par_chunks_mut(nfft).enumerate().for_each_init(
        || vec![Complex64::default(); bins],
        |buffer, (m, out)| {
            buffer.copy_from_slice(&spectrum[m][..bins]);
            // DC and Nyquist are real for a real signal, as torch's C2R transform assumes.
            buffer[0].im = 0.0;
            buffer[bins - 1].im = 0.0;
            plan.process(buffer, out).expect("buffer sizes match the plan");
            for i in 0..nfft {
                out[i] = out[i] / nfft as f64 * window[i];
            }
        },
    );
    let total = nfft + hop * frames.saturating_sub(1);
    let mut y = vec![0.0f64; total];
    let mut window_sum = vec![0.0f64; total];
    for m in 0..frames {
        let p = m * hop;
        for i in 0..nfft {
            y[p + i] += frame_out[m * nfft + i];
            window_sum[p + i] += window[i] * window[i];
        }
    }
    let start = nfft / 2;
    (0..total.saturating_sub(nfft))
        .map(|i| {
            let j = start + i;
            if window_sum[j] > 1e-11 { y[j] / window_sum[j] } else { 0.0 }
        })
        .collect()
}

/// numpy.pad(mode="reflect")'s source index: mirror without repeating the edge, repeated for pads
/// longer than the signal. A single sample is repeated, as numpy does.
pub fn reflect_index(i: i64, length: usize) -> usize {
    if length == 1 {
        return 0;
    }
    let period = 2 * (length as i64 - 1);
    let m = i.rem_euclid(period);
    (if m < length as i64 { m } else { period - m }) as usize
}

pub fn reflect_pad(x: &[f64], left: usize, right: usize) -> Vec<f64> {
    assert!(!x.is_empty(), "Cannot reflect-pad an empty signal.");
    (0..left + x.len() + right).map(|i| x[reflect_index(i as i64 - left as i64, x.len())]).collect()
}

pub fn max_abs(x: &[f64]) -> f64 {
    x.iter().fold(0.0, |max, v| max.max(v.abs()))
}

pub fn max_abs_f32(x: &[f32]) -> f64 {
    x.iter().fold(0.0, |max, &v| max.max(v.abs() as f64))
}

/// numpy.interp: linear, clamped to the end values outside `xp`.
pub fn interp_linear(x: &[f64], xp: &[f64], fp: &[f64]) -> Vec<f64> {
    let last = xp.len() - 1;
    let mut j = 0;
    x.iter()
        .map(|&v| {
            if v <= xp[0] {
                return fp[0];
            }
            if v >= xp[last] {
                return fp[last];
            }
            // x is usually increasing; restart the search when it isn't.
            if j >= last || xp[j] > v {
                j = 0;
            }
            while xp[j + 1] <= v {
                j += 1;
            }
            let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
            slope * (v - xp[j]) + fp[j]
        })
        .collect()
}

/// The interval i with xp[i] <= v < xp[i + 1], the last interval for v at the right end, clamped
/// to the ends outside `xp` (searchsorted as scipy's interp1d and PPoly use it).
pub fn interval(xp: &[f64], v: f64) -> usize {
    let mut lo = 0;
    let mut hi = xp.len() - 1;
    if v >= xp[hi] {
        return hi - 1;
    }
    if v < xp[0] {
        return 0;
    }
    while hi - lo > 1 {
        let mid = (lo + hi) >> 1;
        if xp[mid] <= v {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// scipy.interpolate.Akima1DInterpolator (method="akima") evaluated at `x`. Fewer than three
/// points, which Akima can't take, fall back to linear (two) or constant (one).
pub fn interp_akima(xp: &[f64], yp: &[f64], x: &[f64]) -> Vec<f64> {
    let n = xp.len();
    if n < 3 {
        if n == 2 {
            return interp_linear(x, xp, yp);
        }
        return vec![yp[0]; x.len()];
    }
    let m: Vec<f64> = (0..n - 1).map(|i| (yp[i + 1] - yp[i]) / (xp[i + 1] - xp[i])).collect();
    let mm = 2.0 * m[0] - m[1];
    let mmm = 2.0 * mm - m[0];
    let mp = 2.0 * m[n - 2] - m[n - 3];
    let mpp = 2.0 * mp - m[n - 2];
    let m1: Vec<f64> = [mmm, mm].into_iter().chain(m.iter().copied()).chain([mp, mpp]).collect();
    let dm: Vec<f64> = (0..n + 2).map(|i| (m1[i + 1] - m1[i]).abs()).collect();
    let f12: Vec<f64> = (0..n).map(|i| dm[i + 2] + dm[i]).collect();
    let f12_max = f12.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let t: Vec<f64> = (0..n)
        .map(|i| {
            let (f1, f2) = (dm[i + 2], dm[i]);
            if f12[i] > 1e-9 * f12_max { (f1 * m1[i + 1] + f2 * m1[i + 2]) / f12[i] } else { 0.5 * (m1[i + 3] + m1[i]) }
        })
        .collect();
    // CubicHermiteSpline coefficients, evaluated as PPoly.
    x.iter()
        .map(|&v| {
            let i = interval(xp, v);
            let dx = xp[i + 1] - xp[i];
            let slope = (yp[i + 1] - yp[i]) / dx;
            let tt = (t[i] + t[i + 1] - 2.0 * slope) / dx;
            let c0 = tt / dx;
            let c1 = (slope - t[i]) / dx - tt;
            let s = v - xp[i];
            ((c0 * s + c1) * s + t[i]) * s + yp[i]
        })
        .collect()
}

/// numpy.gradient(f, x): second-order central differences, first-order at the ends.
pub fn gradient(f: &[f64], x: &[f64]) -> Vec<f64> {
    let n = f.len();
    assert!(n >= 2, "Gradient needs at least two points.");
    let mut g = vec![0.0; n];
    for i in 1..n - 1 {
        let dx1 = x[i] - x[i - 1];
        let dx2 = x[i + 1] - x[i];
        let a = -dx2 / (dx1 * (dx1 + dx2));
        let b = (dx2 - dx1) / (dx1 * dx2);
        let c = dx1 / (dx2 * (dx1 + dx2));
        g[i] = a * f[i - 1] + b * f[i] + c * f[i + 1];
    }
    g[0] = (f[1] - f[0]) / (x[1] - x[0]);
    g[n - 1] = (f[n - 1] - f[n - 2]) / (x[n - 1] - x[n - 2]);
    g
}

/// scipy.signal.butter(order, wn, "high", output="sos"): analog prototype, lp2hp, bilinear,
/// conjugate pole pairs with the gain in the first section and the poles nearest the unit circle
/// last, as zpk2sos orders them.
pub fn butter_highpass_sos(order: usize, wn: f64) -> Vec<[f64; 6]> {
    // fs = 2 in scipy's normalized design.
    let warped = 4.0 * (std::f64::consts::PI * wn / 2.0).tan();
    let mut poles = Vec::with_capacity(order);
    let mut gain_num = Complex64::new(1.0, 0.0);
    let mut gain_den = Complex64::new(1.0, 0.0);
    for k in 0..order {
        // buttap: -exp(i pi m / (2 order)), m = -order+1, -order+3, ..., order-1.
        let m_index = -(order as i64) + 1 + 2 * k as i64;
        let analog = -Complex64::new(0.0, std::f64::consts::PI * m_index as f64 / (2.0 * order as f64)).exp();
        let hp = warped / analog;
        poles.push((4.0 + hp) / (4.0 - hp));
        // Zeros of the high-pass are at s = 0: (fs2 - 0) over (fs2 - p).
        gain_num *= 4.0;
        gain_den *= 4.0 - hp;
    }
    let gain = (gain_num / gain_den).re;
    let real_pole = poles.iter().find(|p| p.im.abs() < 1e-12).map(|p| p.re);
    let mut pairs: Vec<Complex64> = poles.iter().copied().filter(|p| p.im.abs() >= 1e-12 && p.im > 0.0).collect();
    pairs.sort_by(|a, b| a.norm().total_cmp(&b.norm()));
    let mut sections: Vec<[f64; 6]> = Vec::new();
    if let Some(p) = real_pole {
        sections.push([1.0, -1.0, 0.0, 1.0, -p, 0.0]);
    }
    for p in pairs {
        sections.push([1.0, -2.0, 1.0, 1.0, -2.0 * p.re, p.re * p.re + p.im * p.im]);
    }
    for coefficient in &mut sections[0][..3] {
        *coefficient *= gain;
    }
    sections
}

/// scipy.signal.sosfilt with zero initial state.
pub fn sos_filter(sos: &[[f64; 6]], x: &[f64]) -> Vec<f64> {
    let mut y = x.to_vec();
    for s in sos {
        biquad(s[0] / s[3], s[1] / s[3], s[2] / s[3], s[4] / s[3], s[5] / s[3], &mut y);
    }
    y
}

/// Direct form II transposed biquad in place (scipy.signal.lfilter for 3-tap b, a).
pub fn biquad(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64, y: &mut [f64]) {
    let (mut z1, mut z2) = (0.0, 0.0);
    for v in y.iter_mut() {
        let xi = *v;
        let yi = b0 * xi + z1;
        z1 = b1 * xi - a1 * yi + z2;
        z2 = b2 * xi - a2 * yi;
        *v = yi;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rand::{Rng, SeedableRng};

    use super::*;

    pub(crate) fn noise(n: usize, seed: u64) -> Vec<f64> {
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
        (0..n).map(|_| rng.gen_range(-1.0..1.0)).collect()
    }

    #[test]
    fn the_real_dft_matches_a_direct_dft_for_any_length() {
        for n in [2048usize, 2170, 1999] {
            let x = noise(n, n as u64);
            let mut bins = vec![Complex64::default(); n / 2 + 1];

            RealDft::new(n).forward(&x, &mut bins);

            for k in [0, 1, 7, n / 3, n / 2] {
                let direct: Complex64 = (0..n)
                    .map(|i| {
                        let angle = -2.0 * std::f64::consts::PI * ((k * i) % n) as f64 / n as f64;
                        x[i] * Complex64::new(angle.cos(), angle.sin())
                    })
                    .sum();
                assert!((direct - bins[k]).norm() < 1e-8, "n {n} bin {k}");
            }
        }
    }

    #[test]
    fn the_stft_round_trips() {
        let x = noise(512 * 40, 1);
        let window = hann_window(2048);

        let y = istft(&stft_spectrum(&x, 2048, 512, &window), 2048, 512, &window);

        assert_eq!(y.len(), x.len());
        let max_error = x.iter().zip(&y).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(max_error < 1e-9, "max error {max_error}");
    }

    #[test]
    fn reflect_pad_matches_numpy() {
        assert_eq!(reflect_pad(&[1.0, 2.0, 3.0], 2, 5), vec![3.0, 2.0, 1.0, 2.0, 3.0, 2.0, 1.0, 2.0, 3.0, 2.0]);
        assert_eq!(reflect_pad(&[4.0], 1, 1), vec![4.0, 4.0, 4.0]);
    }

    #[test]
    fn akima_reproduces_lines_and_knots() {
        let xp = [0.0, 0.5, 1.5, 2.0, 3.25, 4.0];
        let line: Vec<f64> = xp.iter().map(|v| 3.0 * v - 1.0).collect();
        let x = [0.0, 0.2, 0.5, 1.1, 2.7, 3.9, 4.0];

        let y = interp_akima(&xp, &line, &x);
        let bumpy = [0.0, 1.0, -1.0, 2.0, 0.0, 5.0];
        let knots = interp_akima(&xp, &bumpy, &xp);

        for (xi, yi) in x.iter().zip(&y) {
            assert!((3.0 * xi - 1.0 - yi).abs() < 1e-12);
        }
        for (expected, actual) in bumpy.iter().zip(&knots) {
            assert!((expected - actual).abs() < 1e-12);
        }
    }

    #[test]
    fn the_gradient_is_exact_for_quadratics() {
        let x: Vec<f64> = (0..10).map(|i| i as f64 * 0.25).collect();
        let f: Vec<f64> = x.iter().map(|v| v * v).collect();

        let g = gradient(&f, &x);

        for i in 1..x.len() - 1 {
            assert!((2.0 * x[i] - g[i]).abs() < 1e-12);
        }
        assert!(((f[1] - f[0]) / 0.25 - g[0]).abs() < 1e-12);
    }

    #[test]
    fn butterworth_highpass_is_3db_down_at_the_cutoff_and_falls_20db_per_order_per_decade() {
        for (order, cutoff_hz) in [(4usize, 400.0f64), (2, 20.0)] {
            let sos = butter_highpass_sos(order, cutoff_hz / 22050.0);
            let gain = |hz: f64| {
                let z = Complex64::new(0.0, std::f64::consts::PI * hz / 22050.0).exp();
                sos.iter()
                    .map(|s| (s[0] + s[1] / z + s[2] / (z * z)) / (s[3] + s[4] / z + s[5] / (z * z)))
                    .product::<Complex64>()
                    .norm()
            };

            assert_eq!(sos.len(), order / 2);
            assert!((gain(cutoff_hz) - 1.0 / 2f64.sqrt()).abs() < 1e-6);
            assert!((gain(22050.0) - 1.0).abs() < 1e-6);
            let decade_below = gain(cutoff_hz / 10.0);
            let expected = 10f64.powi(-(order as i32));
            assert!(decade_below > 0.5 * expected && decade_below < 2.0 * expected);
        }
    }
}
