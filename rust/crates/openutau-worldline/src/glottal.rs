//! Tension as the glottal source's shape parameter Rd (C# `Analysis/GlottalRd.cs`) on the
//! Liljencrants-Fant model (C# `Analysis/LfModel.cs`, ported from ciglet: cig_lfmodel_from_rd,
//! lfparam_from_lfmodel, cig_lfmodel_spectrum and cig_fzero).
//!
//! ciglet: Copyright (c) 2016-2019, Kanru Hua. All rights reserved. Redistribution and use in
//! source and binary forms, with or without modification, are permitted under the 3-clause BSD
//! license terms reproduced in `OpenUtau.Core/Analysis/LfModel.cs`.
//!
//! Rd per frame is fitted to the harmonic amplitudes; lower Rd is a tenser, brighter source. The
//! first harmonic is the reference: an edit leaves it as is and reshapes the rest.

use std::f64::consts::PI;
use std::sync::OnceLock;

pub const MIN_RD: f64 = 0.02;
pub const MAX_RD: f64 = 3.0;
/// The highest harmonic frequency the fit looks at.
pub const MAX_FIT_HZ: f64 = 8000.0;
const MAX_FIT_HARMONICS: usize = 80;
const GRID_SIZE: usize = 64;
const LIP_RADIUS_CM: f64 = 1.5;

/// `System.Numerics.Complex` arithmetic, whose division and magnitude formulas are kept so
/// spectra match the C# build to rounding.
#[derive(Clone, Copy, Debug)]
struct Complex {
    re: f64,
    im: f64,
}

impl Complex {
    const ONE: Complex = Complex { re: 1.0, im: 0.0 };

    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    fn exp(self) -> Self {
        let exp_re = self.re.exp();
        Self::new(exp_re * self.im.cos(), exp_re * self.im.sin())
    }

    fn magnitude(self) -> f64 {
        let a = self.re.abs();
        let b = self.im.abs();
        let (small, large) = if a < b { (a, b) } else { (b, a) };
        if small == 0.0 {
            large
        } else if large == f64::INFINITY && !small.is_nan() {
            f64::INFINITY
        } else {
            let ratio = small / large;
            large * (1.0 + ratio * ratio).sqrt()
        }
    }

    fn scale(self, k: f64) -> Self {
        Self::new(k * self.re, k * self.im)
    }
}

impl std::ops::Add for Complex {
    type Output = Complex;
    fn add(self, rhs: Complex) -> Complex {
        Complex::new(self.re + rhs.re, self.im + rhs.im)
    }
}

impl std::ops::Sub for Complex {
    type Output = Complex;
    fn sub(self, rhs: Complex) -> Complex {
        Complex::new(self.re - rhs.re, self.im - rhs.im)
    }
}

impl std::ops::Mul for Complex {
    type Output = Complex;
    fn mul(self, rhs: Complex) -> Complex {
        Complex::new(
            self.re * rhs.re - self.im * rhs.im,
            self.im * rhs.re + self.re * rhs.im,
        )
    }
}

impl std::ops::Div for Complex {
    type Output = Complex;
    fn div(self, rhs: Complex) -> Complex {
        let (a, b, c, d) = (self.re, self.im, rhs.re, rhs.im);
        if d.abs() < c.abs() {
            let doc = d / c;
            Complex::new((a + b * doc) / (c + d * doc), (b - a * doc) / (c + d * doc))
        } else {
            let cod = c / d;
            Complex::new(
                (b + a * cod) / (d + c * cod),
                (-a + b * cod) / (d + c * cod),
            )
        }
    }
}

/// LF timing parameters as fractions of the period `t0`, and the excitation `ee`.
#[derive(Clone, Copy, Debug)]
pub struct LfModel {
    pub tp: f64,
    pub te: f64,
    pub ta: f64,
    pub t0: f64,
    pub ee: f64,
}

impl LfModel {
    /// Fant 1995, Huber & Roebel 2014.
    pub fn from_rd(rd: f64, t0: f64, ee: f64) -> Self {
        let rap = if rd < 0.21 {
            1e-6
        } else if rd < 2.7 {
            (-1.0 + 4.8 * rd) / 100.0
        } else {
            0.323 / rd
        };
        let oq_upp = 1.0 - 1.0 / (2.17 * rd);
        let (rkp, rgp) = if rd < 2.7 {
            let rkp = (22.4 + 11.8 * rd) / 100.0;
            (rkp, 0.25 * rkp / ((0.11 * rd) / (0.5 + 1.2 * rkp) - rap))
        } else {
            let rgp = 9.3552e-3 + 596e-2 / (7.96 - 2.0 * oq_upp);
            (2.0 * rgp * oq_upp - 1.0428, rgp)
        };
        let tp = 1.0 / (2.0 * rgp);
        let te = tp * (rkp + 1.0);
        Self {
            tp,
            te,
            ta: rap,
            t0,
            ee,
        }
    }

    /// Magnitudes of the glottal flow derivative spectrum at `freq` (Hz), after Doval &
    /// d'Alessandro 1997.
    pub fn spectrum(&self, freq: &[f64]) -> Vec<f64> {
        let p = LfParam::from_model(self);
        let e1e_ta = p.e * (1.0 - p.e * p.ta);
        freq.iter()
            .map(|&f| {
                let omega = 2.0 * PI * f / p.scale;
                let a_sub_ipif = Complex::new(p.a, -omega);
                let p1 = Complex::new(p.e0, 0.0)
                    / (a_sub_ipif * a_sub_ipif + Complex::new(p.wg * p.wg, 0.0));
                let p2 = Complex::new(p.wg, 0.0)
                    + (a_sub_ipif.scale(p.te)).exp()
                        * (a_sub_ipif.scale(p.sin_wg_te) - Complex::new(p.wg * p.cos_wg_te, 0.0));
                let p3 = Complex::new(0.0, -omega * p.te).exp().scale(self.ee)
                    / (Complex::new(0.0, p.e * p.ta * omega) * Complex::new(p.e, omega));
                // Approximated below 1, for numerical stability.
                let p4 = if e1e_ta < 1.0 {
                    Complex::new(0.0, -p.e * p.ta * omega)
                } else {
                    (Complex::ONE - Complex::new(0.0, -omega * (p.t0 - p.te)).exp()).scale(e1e_ta)
                        - Complex::new(0.0, p.e * p.ta * omega)
                };
                let magnitude = (p1 * p2 + p3 * p4).magnitude();
                if magnitude.is_nan() {
                    0.0
                } else {
                    magnitude
                }
            })
            .collect()
    }
}

#[derive(Clone, Copy, Default)]
struct LfParam {
    t0: f64,
    te: f64,
    tp: f64,
    ta: f64,
    wg: f64,
    sin_wg_te: f64,
    cos_wg_te: f64,
    e: f64,
    big_a: f64,
    a: f64,
    e0: f64,
    scale: f64,
}

impl LfParam {
    fn from_model(model: &LfModel) -> Self {
        const MAX_HZ: f64 = 800.0;
        let mut scale = 1.0;
        let mut t0 = model.t0;
        if t0 < 1.0 / MAX_HZ {
            scale = 1.0 / t0 / MAX_HZ;
            t0 = 1.0 / MAX_HZ;
        }
        let mut p = LfParam {
            t0,
            te: t0 * model.te,
            tp: t0 * model.tp,
            ta: t0 * model.ta,
            scale,
            ..Default::default()
        };
        p.wg = PI / p.tp;
        p.sin_wg_te = (p.wg * p.te).sin();
        p.cos_wg_te = (p.wg * p.te).cos();
        let e = fzero(|x| p.e_func(x), 1.0, 2.0 / (p.ta + 1e-9));
        let e_te_t0 = (e * (p.te - p.t0)).exp();
        p.big_a = (1.0 - e_te_t0) / (e * e * p.ta) + (p.te - p.t0) * e_te_t0 / (e * p.ta);
        p.e = e;
        p.a = p.newton_search();
        p.e0 = -model.ee / ((p.a * p.te).exp() * p.sin_wg_te);
        p
    }

    fn e_func(&self, x: f64) -> f64 {
        1.0 - ((self.te - self.t0) * x).exp() - self.ta * x
    }

    fn a_func(&self, x: f64) -> f64 {
        let c = self.wg * self.wg * self.sin_wg_te * self.big_a - self.wg * self.cos_wg_te;
        self.sin_wg_te * self.big_a * x * x
            + self.sin_wg_te * x
            + self.wg * (-x * self.te).exp()
            + c
    }

    fn a_deriv(&self, x: f64) -> f64 {
        2.0 * self.sin_wg_te * self.big_a * x + self.sin_wg_te
            - self.wg * self.te * (-x * self.te).exp()
    }

    fn newton_search(&self) -> f64 {
        let mut a = 0.0;
        for _ in 0..8 {
            a -= self.a_func(a) / self.a_deriv(a);
        }
        a
    }
}

/// Brent's root finding on [xmin, xmax].
fn fzero(func: impl Fn(f64) -> f64, xmin: f64, xmax: f64) -> f64 {
    const EPS: f64 = 1e-8;
    let (mut a, mut b) = (xmin, xmax);
    let (mut fa, mut fb) = (func(a), func(b));
    if fa * fb >= 0.0 {
        return (a + b) / 2.0;
    }
    let (mut c, mut fc);
    if fa.abs() < fb.abs() {
        c = b;
        b = a;
        a = c;
        fc = fb;
        fb = fa;
        fa = fc;
    } else {
        c = a;
        fc = fa;
    }
    let mut d = 0.0;
    let mut mflag = true;
    while fb.abs() > EPS && (a - b).abs() > EPS {
        let mut s = if fa != fc && fb != fc {
            a * fb * fc / (fa - fb) / (fa - fc)
                + b * fa * fc / (fb - fa) / (fb - fc)
                + c * fa * fb / (fc - fa) / (fc - fb)
        } else {
            b - fb * (b - a) / (fb - fa)
        };
        if (s < (3.0 * a + b) / 4.0 || s > b)
            || (mflag && (s - b).abs() >= (b - c).abs() * 0.5)
            || (!mflag && (s - b).abs() >= (c - d).abs() * 0.5)
            || (mflag && (b - c).abs() < EPS)
            || (!mflag && (c - d).abs() < EPS)
        {
            s = (a + b) / 2.0;
            if s == b || s == a {
                break;
            }
            mflag = true;
        } else {
            mflag = false;
        }
        let fs = func(s);
        d = c;
        c = b;
        fc = fb;
        if fa * fs < 0.0 {
            b = s;
            fb = fs;
        } else {
            a = s;
            fa = fs;
        }
        if fa.abs() < fb.abs() {
            std::mem::swap(&mut a, &mut b);
            std::mem::swap(&mut fa, &mut fb);
        }
    }
    b
}

fn rd_grid(g: usize) -> f64 {
    MIN_RD + (MAX_RD - MIN_RD) * g as f64 / (GRID_SIZE - 1) as f64
}

/// Glottal flow power per harmonic for each grid Rd. Over harmonic numbers the LF shape does
/// not depend on f0 (below the model's 800 Hz limit), so one f0 serves all.
fn flow_power() -> &'static [Vec<f64>] {
    static FLOW_POWER: OnceLock<Vec<Vec<f64>>> = OnceLock::new();
    FLOW_POWER.get_or_init(|| {
        (0..GRID_SIZE)
            .map(|g| {
                flow_shape(rd_grid(g), 200.0, MAX_FIT_HARMONICS)
                    .iter()
                    .map(|v| v * v)
                    .collect()
            })
            .collect()
    })
}

/// The Rd for a tension value (-100..100): +100 halves Rd, -100 doubles it.
pub fn tense_rd(rd: f64, tension: f64) -> f64 {
    (rd * 2f64.powf(-tension / 100.0)).clamp(MIN_RD, MAX_RD)
}

/// Glottal flow amplitudes (the LF derivative over frequency) at harmonics 1..n of f0, relative
/// to the first.
pub fn flow_shape(rd: f64, f0: f64, n: usize) -> Vec<f64> {
    let freq: Vec<f64> = (0..n).map(|k| (k + 1) as f64 * f0).collect();
    let mut shape = LfModel::from_rd(rd, 1.0 / f0, 1.0).spectrum(&freq);
    let Some(&first) = shape.first() else {
        return shape;
    };
    for (k, v) in shape.iter_mut().enumerate() {
        *v = if first > 0.0 {
            *v / (k + 1) as f64 / first
        } else {
            1.0
        };
    }
    shape
}

/// Lip radiation of a piston in a baffle: |j w L R / (R + j w L)|, with R and L the radiation
/// resistance and inductance for the lip radius.
pub fn lip_gain(hz: f64) -> f64 {
    let r = 128.0 / (9.0 * PI * PI);
    let l = 8.0 * LIP_RADIUS_CM / 100.0 / (3.0 * PI * 340.0);
    let wl = 2.0 * PI * hz * l;
    wl * r / (r * r + wl * wl).sqrt()
}

/// The Rd whose glottal flow spectrum best matches the amplitudes of harmonics 1..n of f0, after
/// removing lip radiation: Itakura-Saito distance on power, with the model's gain set by the
/// first harmonic, minimized over an Rd grid and refined between points.
pub fn fit(amplitudes: &[f64], f0: f64) -> f64 {
    let n = amplitudes.len().min(MAX_FIT_HARMONICS);
    if n < 2 {
        return 1.0;
    }
    let power: Vec<f64> = (0..n)
        .map(|k| {
            let a = amplitudes[k] / lip_gain((k + 1) as f64 * f0);
            a * a + 1e-20
        })
        .collect();
    let distance: Vec<f64> = flow_power()
        .iter()
        .map(|model| {
            let gain = power[0] / model[0];
            let sum: f64 = (0..n)
                .map(|k| {
                    let ratio = power[k] / (model[k] * gain + 1e-30);
                    ratio - ratio.ln() - 1.0
                })
                .fold(0.0, |acc, v| acc + v);
            sum / n as f64
        })
        .collect();
    let mut best = 0;
    for g in 1..GRID_SIZE {
        if distance[g] < distance[best] {
            best = g;
        }
    }
    let mut index = best as f64;
    if best > 0 && best < GRID_SIZE - 1 {
        let (y0, y1, y2) = (distance[best - 1], distance[best], distance[best + 1]);
        let curvature = y0 - 2.0 * y1 + y2;
        if curvature > 0.0 {
            index = best as f64 + (0.5 * (y0 - y2) / curvature).clamp(-0.5, 0.5);
        }
    }
    MIN_RD + (MAX_RD - MIN_RD) * index / (GRID_SIZE - 1) as f64
}

/// An Rd track with unvoiced frames filled from the nearest voiced ones, smoothed by a moving
/// average of `window` frames. All-unvoiced gives 1.
pub fn smooth(rd: &[f64], voiced: &[bool], window: usize) -> Vec<f64> {
    let n = rd.len();
    let known: Vec<usize> = (0..n).filter(|&i| voiced[i]).collect();
    let (Some(&first), Some(&last)) = (known.first(), known.last()) else {
        return vec![1.0; n];
    };
    let mut filled = vec![0.0; n];
    let mut j = 0;
    for (i, value) in filled.iter_mut().enumerate() {
        while j + 1 < known.len() && known[j + 1] <= i {
            j += 1;
        }
        *value = if i <= first {
            rd[first]
        } else if i >= last {
            rd[last]
        } else {
            let (a, b) = (known[j], known[j + 1]);
            rd[a] + (rd[b] - rd[a]) * (i - a) as f64 / (b - a) as f64
        };
    }
    if window <= 1 {
        return filled;
    }
    let half = (window / 2) as i64;
    (0..n as i64)
        .map(|i| {
            let sum = (-half..window as i64 - half).fold(0.0, |acc, w| {
                acc + filled[(i + w).clamp(0, n as i64 - 1) as usize]
            });
            sum / window as f64
        })
        .collect()
}

/// Amplitude gains of harmonics 1..n of f0 when Rd moves from `rd` to `rd2` (the first is 1).
pub fn gains(rd: f64, rd2: f64, f0: f64, n: usize) -> Vec<f64> {
    let from = flow_shape(rd, f0, n);
    let to = flow_shape(rd2, f0, n);
    from.iter()
        .zip(&to)
        .map(|(&from, &to)| if from > 0.0 { to / from } else { 1.0 })
        .collect()
}

/// The gain at a frequency from per-harmonic gains of f0: log-linear between harmonics, 1 below
/// the first, the last one above the last.
pub fn gain_at(gains: &[f64], f0: f64, hz: f64) -> f64 {
    let k = hz / f0 - 1.0;
    let Some(&last) = gains.last() else {
        return 1.0;
    };
    if k <= 0.0 {
        return 1.0;
    }
    if k >= (gains.len() - 1) as f64 {
        return last;
    }
    let i = k as usize;
    let t = k - i as f64;
    (gains[i].max(1e-9).ln() * (1.0 - t) + gains[i + 1].max(1e-9).ln() * t).exp()
}
