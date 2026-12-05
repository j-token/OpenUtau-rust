//! worldline/model/effects.cpp: gender shift, tension coefficients and the resampler auto gain.

use crate::spline::CubicSpline;

/// Output bin i samples the input envelope at bin `i * ratio`: `(index, weight)` of the
/// linear interpolation between `index` and `index + 1`.
fn gender_weights(width: usize, ratio: f64, indexes: &mut Vec<usize>, weights: &mut Vec<f64>) {
    indexes.clear();
    weights.clear();
    for i in 0..width {
        let p = (i as f64 * ratio).min(width as f64 - 1.0);
        let i1 = (p.floor() as i32).min(width as i32 - 2);
        indexes.push(i1 as usize);
        weights.push(p - i1 as f64);
    }
}

/// Reusable buffers for `shift_gender`, so a frame loop does not allocate.
#[derive(Default)]
pub struct GenderShifter {
    indexes: Vec<usize>,
    weights: Vec<f64>,
    temp: Vec<f64>,
    ratio: f64,
}

impl GenderShifter {
    /// Shifts the envelope `sp` by `value` cents of a semitone (`2^(value / 100)`).
    pub fn shift(&mut self, sp: &mut [f64], value: i64) {
        let width = sp.len();
        let ratio = 2.0f64.powf(value as f64 * 0.01);
        if ratio == 1.0 || ratio <= 0.0 || width < 2 {
            return;
        }
        if ratio != self.ratio || self.indexes.len() != width {
            gender_weights(width, ratio, &mut self.indexes, &mut self.weights);
            self.ratio = ratio;
        }
        self.temp.clear();
        self.temp.extend_from_slice(sp);
        for i in 0..width {
            let i1 = self.indexes[i];
            let t = self.weights[i];
            sp[i] = self.temp[i1] * (1.0 - t) + self.temp[i1 + 1] * t;
        }
    }
}

/// `ShiftGender(double* sp, int width, int value)`.
pub fn shift_gender(sp: &mut [f64], value: i64) {
    GenderShifter::default().shift(sp, value);
}

/// `ShiftGender(std::vector<std::vector<double>>& sp, int value)`: every frame of `sp`.
pub fn shift_gender_frames(sp: &mut [Vec<f64>], value: i64) {
    let mut shifter = GenderShifter::default();
    for frame in sp {
        shifter.shift(frame, value);
    }
}

fn logspace(vec: &mut [f64], i0: usize, i1: usize, power: f64, v0: f64, v1: f64) {
    let delta = (v1 - v0) / (i1 as f64 - i0 as f64);
    let mut v = v0;
    for e in &mut vec[i0..i1] {
        *e = power.powf(v);
        v += delta;
    }
}

/// `GetTensionCoefficients1`: the older fixed-shape tension curve, unused by synthesis.
pub fn get_tension_coefficients1(value: i64, width: usize) -> Vec<f64> {
    let mut envelope = vec![0.0; width];
    let p1 = (75.0 / 1024.0 * width as f64) as usize;
    let p2 = (450.0 / 1024.0 * width as f64) as usize;
    let p3 = (525.0 / 1024.0 * width as f64) as usize;
    let p4 = (585.0 / 1024.0 * width as f64) as usize;
    let factor = value as f64 * 0.01;
    logspace(&mut envelope, 0, p1, 8.0, 0.0 * factor, 1.0 * factor);
    logspace(&mut envelope, p1, p2, 8.0, 1.0 * factor, 2.0 * factor);
    logspace(&mut envelope, p2, p3, 8.0, 2.0 * factor, 0.0 * factor);
    logspace(&mut envelope, p3, p4, 8.0, 0.0 * factor, -0.75 * factor);
    logspace(
        &mut envelope,
        p4,
        width,
        8.0,
        -0.75 * factor,
        -0.75 * factor,
    );
    envelope
}

/// `GetTensionCoefficients`: power gains per bin for tension `value` in [-100, 100].
pub fn get_tension_coefficients(f0: f64, fs: i32, value: i64, width: usize, envelope: &mut [f64]) {
    envelope[..width].fill(1.0);
    // At 0 every spline knot is 0, so the spline is 0 everywhere and exp gives exactly 1.
    let is_neutral = value == 0 && f0.is_finite();
    if f0 < 50.0 || is_neutral {
        return;
    }
    let v = value as f64 * 0.01;
    let s0 = -1.5 * v;
    let s1 = if v < 0.0 { 4.0 * v } else { 2.0 * v };
    let mut px = Vec::new();
    let mut py = Vec::new();
    // fs / 2 is an integer division in C.
    let f0_bins = f0 / (fs / 2) as f64 * width as f64;
    let mut x = 0i32;
    px.push(x as f64 * f0_bins);
    py.push(s0);
    x += 1;
    px.push(x as f64 * f0_bins);
    py.push(s0);
    x += 3;
    while (x as f64 * f0_bins) < 250.0 {
        px.push(x as f64 * f0_bins);
        py.push(s1);
        x += 1;
    }
    while (x as f64 * f0_bins) < 350.0 {
        x += 1;
    }
    while (x as f64 * f0_bins) < width as f64 + f0_bins {
        px.push(x as f64 * f0_bins);
        py.push(0.0);
        x += 1;
    }
    let spline = CubicSpline::new(&px, &py);
    for (i, e) in envelope[..width].iter_mut().enumerate() {
        *e = spline.eval(i as f64).exp();
    }
}

/// `AutoGain`: scales `samples` by `volume`% and by `(0.5 / peak)^(peak_comp / 100)`, where
/// the peak blends the synthesized section's with the whole source's by voiced ratio so that
/// consonants are not overamplified.
pub fn auto_gain(
    samples: &mut [f64],
    src_max: f64,
    out_max: f64,
    voiced_ratio: f64,
    volume: i32,
    peak_comp: i32,
) {
    let weight = 1.0 / (1.0 + (5.0 - 10.0 * voiced_ratio).exp());
    let max = out_max * weight + src_max * (1.0 - weight);
    let gain = volume as f64 * 0.01;
    let auto_gain = if max == 0.0 {
        1.0
    } else {
        (0.5 / max).powf(peak_comp as f64 * 0.01)
    };
    if auto_gain * gain != 1.0 {
        for s in samples {
            *s = *s * auto_gain * gain;
        }
    }
}
