//! WORLD's common.cpp and constantnumbers.h.

use super::fft::{Complex, ComplexFft, RealFft};
use super::matlab::interp1q;

pub const CUT_OFF: f64 = 50.0;
pub const FLOOR_F0_STONE_MASK: f64 = 40.0;
pub const PI: f64 = std::f64::consts::PI;
pub const MY_SAFE_GUARD_MINIMUM: f64 = 0.000000000001;
pub const EPS: f64 = 0.00000000000000022204460492503131;
pub const FLOOR_F0: f64 = 71.0;
pub const CEIL_F0: f64 = 800.0;
pub const DEFAULT_F0: f64 = 500.0;
pub const LOG2: f64 = std::f64::consts::LN_2;
pub const MAXIMUM_VALUE: f64 = 100000.0;
pub const FREQUENCY_INTERVAL: f64 = 3000.0;
pub const UPPER_LIMIT: f64 = 15000.0;
pub const THRESHOLD: f64 = 0.85;
pub const FLOOR_F0_D4C: f64 = 47.0;
pub const M0: f64 = 1127.01048;
pub const F0_MEL: f64 = 700.0;
pub const FLOOR_FREQUENCY: f64 = 40.0;
pub const CEIL_FREQUENCY: f64 = 20000.0;

pub fn get_suitable_fft_size(sample: i32) -> usize {
    2.0f64.powf(((sample as f64).ln() / LOG2) as i32 as f64 + 1.0) as usize
}

pub fn get_safe_aperiodicity(x: f64) -> f64 {
    let lower_bounded = if 0.999999999999 < x {
        0.999999999999
    } else {
        x
    };
    if 0.001 > lower_bounded {
        0.001
    } else {
        lower_bounded
    }
}

pub fn nuttall_window(y: &mut [f64]) {
    let y_length = y.len();
    for i in 0..y_length {
        let tmp = i as f64 / (y_length as f64 - 1.0);
        y[i] = 0.355768 - 0.487396 * (2.0 * PI * tmp).cos() + 0.144232 * (4.0 * PI * tmp).cos()
            - 0.012604 * (6.0 * PI * tmp).cos();
    }
}

/// `DCCorrection` in place: WORLD always passes the same buffer as input and output.
pub fn dc_correction(
    spectrum: &mut [f64],
    f0: f64,
    fs: i32,
    fft_size: usize,
    replica: &mut Vec<f64>,
) {
    let upper_limit = 2 + (f0 * fft_size as f64 / fs as f64) as usize;
    let upper_limit_replica = upper_limit - 1;
    replica.clear();
    replica.resize(upper_limit_replica, 0.0);
    let low_frequency_axis = |i: usize| i as f64 * fs as f64 / fft_size as f64;
    let x = f0 - low_frequency_axis(0);
    let shift = -(fs as f64) / fft_size as f64;
    let y = &spectrum[..upper_limit + 1];
    for i in 0..upper_limit_replica {
        let xi = low_frequency_axis(i);
        let base = ((xi - x) / shift) as i32;
        let fraction = (xi - x) / shift - base as f64;
        let base = base as usize;
        let delta = if base + 1 < y.len() {
            y[base + 1] - y[base]
        } else {
            0.0
        };
        replica[i] = y[base] + delta * fraction;
    }
    for i in 0..upper_limit_replica {
        spectrum[i] += replica[i];
    }
}

/// Buffers for `linear_smoothing`, reused across frames.
#[derive(Default)]
pub struct SmoothingScratch {
    mirroring_spectrum: Vec<f64>,
    mirroring_segment: Vec<f64>,
    frequency_axis: Vec<f64>,
    low_levels: Vec<f64>,
    high_levels: Vec<f64>,
}

/// `LinearSmoothing` in place. The C version reads all of its input before writing its
/// output, so aliasing them, as WORLD mostly does, gives the same result.
pub fn linear_smoothing(
    spectrum: &mut [f64],
    width: f64,
    fs: i32,
    fft_size: usize,
    s: &mut SmoothingScratch,
) {
    let boundary = (width * fft_size as f64 / fs as f64) as usize + 1;
    let half = fft_size / 2;
    let mirror_len = half + boundary * 2 + 1;
    s.mirroring_spectrum.resize(mirror_len, 0.0);
    s.mirroring_segment.resize(mirror_len, 0.0);
    s.frequency_axis.resize(half + 1, 0.0);
    s.low_levels.resize(half + 1, 0.0);
    s.high_levels.resize(half + 1, 0.0);

    let mirroring_spectrum = &mut s.mirroring_spectrum;
    for i in 0..boundary {
        mirroring_spectrum[i] = spectrum[boundary - i];
    }
    for i in boundary..half + boundary {
        mirroring_spectrum[i] = spectrum[i - boundary];
    }
    for i in half + boundary..=half + boundary * 2 {
        mirroring_spectrum[i] = spectrum[half - (i - (half + boundary))];
    }

    let segment = &mut s.mirroring_segment;
    segment[0] = mirroring_spectrum[0] * fs as f64 / fft_size as f64;
    for i in 1..mirror_len {
        segment[i] = mirroring_spectrum[i] * fs as f64 / fft_size as f64 + segment[i - 1];
    }

    for i in 0..=half {
        s.frequency_axis[i] = i as f64 / fft_size as f64 * fs as f64 - width / 2.0;
    }

    let origin_of_mirroring_axis = -(boundary as f64 - 0.5) * fs as f64 / fft_size as f64;
    let discrete_frequency_interval = fs as f64 / fft_size as f64;

    interp1q(
        origin_of_mirroring_axis,
        discrete_frequency_interval,
        segment,
        &s.frequency_axis,
        &mut s.low_levels,
    );
    for i in 0..=half {
        s.frequency_axis[i] += width;
    }
    interp1q(
        origin_of_mirroring_axis,
        discrete_frequency_interval,
        segment,
        &s.frequency_axis,
        &mut s.high_levels,
    );

    for i in 0..=half {
        spectrum[i] = (s.high_levels[i] - s.low_levels[i]) / width;
    }
}

/// `ForwardRealFFT`: a waveform buffer, its spectrum and the plan between them.
pub struct ForwardRealFft {
    pub fft_size: usize,
    pub waveform: Vec<f64>,
    pub spectrum: Vec<Complex>,
    plan: RealFft,
}

impl ForwardRealFft {
    pub fn new(fft_size: usize) -> Self {
        Self {
            fft_size,
            waveform: vec![0.0; fft_size],
            spectrum: vec![[0.0; 2]; fft_size],
            plan: RealFft::new(fft_size),
        }
    }

    pub fn execute(&mut self) {
        self.plan.forward(&self.waveform, &mut self.spectrum);
    }
}

/// `InverseRealFFT`: unnormalized, as FFTW.
pub struct InverseRealFft {
    pub fft_size: usize,
    pub waveform: Vec<f64>,
    pub spectrum: Vec<Complex>,
    plan: RealFft,
}

impl InverseRealFft {
    pub fn new(fft_size: usize) -> Self {
        Self {
            fft_size,
            waveform: vec![0.0; fft_size],
            spectrum: vec![[0.0; 2]; fft_size],
            plan: RealFft::new(fft_size),
        }
    }

    pub fn execute(&mut self) {
        self.plan.backward(&self.spectrum, &mut self.waveform);
    }
}

pub struct InverseComplexFft {
    pub fft_size: usize,
    pub input: Vec<Complex>,
    pub output: Vec<Complex>,
    plan: ComplexFft,
}

impl InverseComplexFft {
    pub fn new(fft_size: usize) -> Self {
        Self {
            fft_size,
            input: vec![[0.0; 2]; fft_size],
            output: vec![[0.0; 2]; fft_size],
            plan: ComplexFft::new(fft_size, false),
        }
    }

    pub fn execute(&mut self) {
        self.plan.execute(&self.input, &mut self.output);
    }
}

/// `MinimumPhaseAnalysis`: the minimum phase spectrum of a log amplitude spectrum.
pub struct MinimumPhaseAnalysis {
    pub fft_size: usize,
    pub log_spectrum: Vec<f64>,
    pub minimum_phase_spectrum: Vec<Complex>,
    cepstrum: Vec<Complex>,
    inverse_fft: RealFft,
    forward_fft: ComplexFft,
}

impl MinimumPhaseAnalysis {
    pub fn new(fft_size: usize) -> Self {
        Self {
            fft_size,
            log_spectrum: vec![0.0; fft_size],
            minimum_phase_spectrum: vec![[0.0; 2]; fft_size],
            cepstrum: vec![[0.0; 2]; fft_size],
            inverse_fft: RealFft::new(fft_size),
            forward_fft: ComplexFft::new(fft_size, true),
        }
    }

    pub fn get_minimum_phase_spectrum(&mut self) {
        let n = self.fft_size;
        for i in n / 2 + 1..n {
            self.log_spectrum[i] = self.log_spectrum[n - i];
        }

        // The forward real plan gives the inverse transform once the imaginary part is negated.
        self.inverse_fft
            .forward(&self.log_spectrum, &mut self.cepstrum);
        let cepstrum = &mut self.cepstrum;
        cepstrum[0][1] *= -1.0;
        for i in 1..n / 2 {
            cepstrum[i][0] *= 2.0;
            cepstrum[i][1] *= -2.0;
        }
        cepstrum[n / 2][1] *= -1.0;
        for c in &mut cepstrum[n / 2 + 1..n] {
            *c = [0.0, 0.0];
        }

        self.forward_fft
            .execute(&self.cepstrum, &mut self.minimum_phase_spectrum);

        let nf = n as f64;
        for s in &mut self.minimum_phase_spectrum[..=n / 2] {
            let tmp = (s[0] / nf).exp();
            let phase = s[1] / nf;
            *s = [tmp * phase.cos(), tmp * phase.sin()];
        }
    }
}
