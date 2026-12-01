use std::f64::consts::PI;

use super::Effect;

const STAGE_LOW_SHELF: usize = 0;
const STAGE_PEAK: usize = 1;
const STAGE_HIGH_SHELF: usize = 2;

/// Three-band RBJ cookbook equaliser: low shelf at 200 Hz, a movable peak, high shelf at 8 kHz.
pub struct BiquadEq {
    channels: usize,
    sample_rate: i32,
    /// Indexed `[channel][stage]`.
    stages: Vec<[Biquad; 3]>,
    bypassed: bool,
}

impl BiquadEq {
    pub fn new(sample_rate: i32, channels: usize) -> Self {
        BiquadEq { channels, sample_rate, stages: vec![[Biquad::default(); 3]; channels], bypassed: true }
    }

    /// All gains in dB.
    pub fn configure(&mut self, low_db: f64, mid_freq: f64, mid_q: f64, mid_db: f64, high_db: f64) {
        const EPS: f64 = 0.01;
        let was_bypassed = self.bypassed;
        self.bypassed = low_db.abs() < EPS && mid_db.abs() < EPS && high_db.abs() < EPS;
        if self.bypassed {
            return;
        }
        if was_bypassed {
            // Filter memory went stale while bypassed (it can be reconfigured live during playback).
            self.reset();
        }
        let fs = self.sample_rate as f64;
        for stages in &mut self.stages {
            stages[STAGE_LOW_SHELF].set_low_shelf(fs, 200.0, low_db);
            stages[STAGE_PEAK].set_peak(fs, mid_freq, mid_q, mid_db);
            stages[STAGE_HIGH_SHELF].set_high_shelf(fs, 8000.0, high_db);
        }
    }

    /// Magnitude response in dB at `freq` Hz, for UI curve display. 0 dB when bypassed.
    pub fn response_db(&self, freq: f64) -> f64 {
        if self.bypassed {
            return 0.0;
        }
        let w = 2.0 * PI * freq / self.sample_rate as f64;
        let stages = &self.stages[0];
        stages[STAGE_LOW_SHELF].magnitude_db(w)
            + stages[STAGE_PEAK].magnitude_db(w)
            + stages[STAGE_HIGH_SHELF].magnitude_db(w)
    }
}

impl Effect for BiquadEq {
    fn process(&mut self, buffer: &mut [f32]) {
        if self.bypassed {
            return;
        }
        let frames = buffer.len() / self.channels;
        for i in 0..frames {
            for (c, stages) in self.stages.iter_mut().enumerate() {
                let idx = i * self.channels + c;
                let mut x = buffer[idx];
                x = stages[STAGE_LOW_SHELF].process(x);
                x = stages[STAGE_PEAK].process(x);
                x = stages[STAGE_HIGH_SHELF].process(x);
                buffer[idx] = x;
            }
        }
    }

    fn reset(&mut self) {
        for stages in &mut self.stages {
            for stage in stages.iter_mut() {
                stage.reset();
            }
        }
    }

    fn is_bypassed(&self) -> bool {
        self.bypassed
    }
}

/// Direct Form I section with f32 coefficients and state, as in the C# original.
#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Biquad { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }
}

impl Biquad {
    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }

    fn magnitude_db(&self, w: f64) -> f64 {
        let (b0, b1, b2, a1, a2) = (self.b0 as f64, self.b1 as f64, self.b2 as f64, self.a1 as f64, self.a2 as f64);
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let nr = b0 + b1 * c1 + b2 * c2;
        let ni = b1 * s1 + b2 * s2;
        let dr = 1.0 + a1 * c1 + a2 * c2;
        let di = a1 * s1 + a2 * s2;
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10()
    }

    fn set_peak(&mut self, fs: f64, f0: f64, q: f64, gain_db: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / fs;
        let cosw = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        self.apply(1.0 + alpha * a, -2.0 * cosw, 1.0 - alpha * a, a0, -2.0 * cosw, 1.0 - alpha / a);
    }

    fn set_low_shelf(&mut self, fs: f64, f0: f64, gain_db: f64) {
        let (a, cosw, beta) = shelf_terms(fs, f0, gain_db);
        let a0 = (a + 1.0) + (a - 1.0) * cosw + beta;
        self.apply(
            a * ((a + 1.0) - (a - 1.0) * cosw + beta),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cosw),
            a * ((a + 1.0) - (a - 1.0) * cosw - beta),
            a0,
            -2.0 * ((a - 1.0) + (a + 1.0) * cosw),
            (a + 1.0) + (a - 1.0) * cosw - beta,
        );
    }

    fn set_high_shelf(&mut self, fs: f64, f0: f64, gain_db: f64) {
        let (a, cosw, beta) = shelf_terms(fs, f0, gain_db);
        let a0 = (a + 1.0) - (a - 1.0) * cosw + beta;
        self.apply(
            a * ((a + 1.0) + (a - 1.0) * cosw + beta),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cosw),
            a * ((a + 1.0) + (a - 1.0) * cosw - beta),
            a0,
            2.0 * ((a - 1.0) - (a + 1.0) * cosw),
            (a + 1.0) - (a - 1.0) * cosw - beta,
        );
    }

    fn apply(&mut self, bb0: f64, bb1: f64, bb2: f64, aa0: f64, aa1: f64, aa2: f64) {
        self.b0 = (bb0 / aa0) as f32;
        self.b1 = (bb1 / aa0) as f32;
        self.b2 = (bb2 / aa0) as f32;
        self.a1 = (aa1 / aa0) as f32;
        self.a2 = (aa2 / aa0) as f32;
    }
}

/// `(A, cos w0, 2 sqrt(A) alpha)` of the cookbook shelf with slope S = 1.
fn shelf_terms(fs: f64, f0: f64, gain_db: f64) -> (f64, f64, f64) {
    let a = 10f64.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * f0 / fs;
    let cosw = w0.cos();
    let sinw = w0.sin();
    let s = 1.0;
    let alpha = sinw / 2.0 * ((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).sqrt();
    let beta = 2.0 * a.sqrt() * alpha;
    (a, cosw, beta)
}
