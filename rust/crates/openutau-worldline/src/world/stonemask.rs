//! WORLD's stonemask.cpp: F0 refinement by instantaneous frequency.

use std::collections::HashMap;

use super::common::{ForwardRealFft, FLOOR_F0_STONE_MASK, LOG2, MY_SAFE_GUARD_MINIMUM, PI};
use super::fft::Complex;
use super::matlab::matlab_round;

/// Buffers for the instantaneous frequency analysis shared by StoneMask and Harvest.
/// WORLD builds a new FFT plan for every frame; plans of one size are identical, so they
/// are cached by size here.
#[derive(Default)]
pub(super) struct InstantaneousFrequency {
    ffts: HashMap<usize, ForwardRealFft>,
    pub base_index: Vec<i32>,
    main_window: Vec<f64>,
    diff_window: Vec<f64>,
    safe_index: Vec<usize>,
    main_spectrum: Vec<Complex>,
    pub power_spectrum: Vec<f64>,
    pub numerator_i: Vec<f64>,
}

impl InstantaneousFrequency {
    /// `GetMainWindow`, `GetDiffWindow` and `GetSpectra` for the windows at `base_index`,
    /// then the power spectrum and the numerator of the instantaneous frequency.
    pub fn analyze(
        &mut self,
        x: &[f64],
        fs: f64,
        current_position: f64,
        window_length_in_time: f64,
        fft_size: usize,
    ) {
        let base_time_length = self.base_index.len();
        self.main_window.resize(base_time_length, 0.0);
        self.diff_window.resize(base_time_length, 0.0);
        self.safe_index.resize(base_time_length, 0);
        for i in 0..base_time_length {
            let tmp = (self.base_index[i] as f64 - 1.0) / fs - current_position;
            self.main_window[i] = 0.42
                + 0.5 * (2.0 * PI * tmp / window_length_in_time).cos()
                + 0.08 * (4.0 * PI * tmp / window_length_in_time).cos();
        }
        let main_window = &self.main_window;
        self.diff_window[0] = -main_window[1] / 2.0;
        for i in 1..base_time_length - 1 {
            self.diff_window[i] = -(main_window[i + 1] - main_window[i - 1]) / 2.0;
        }
        self.diff_window[base_time_length - 1] = main_window[base_time_length - 2] / 2.0;

        let x_last = x.len() as i32 - 1;
        for i in 0..base_time_length {
            self.safe_index[i] = (self.base_index[i] - 1).min(x_last).max(0) as usize;
        }

        let fft = self
            .ffts
            .entry(fft_size)
            .or_insert_with(|| ForwardRealFft::new(fft_size));
        let half = fft_size / 2;
        self.main_spectrum.resize(half + 1, [0.0; 2]);
        self.power_spectrum.resize(half + 1, 0.0);
        self.numerator_i.resize(half + 1, 0.0);

        for i in 0..base_time_length {
            fft.waveform[i] = x[self.safe_index[i]] * self.main_window[i];
        }
        fft.waveform[base_time_length..fft_size].fill(0.0);
        fft.execute();
        self.main_spectrum.copy_from_slice(&fft.spectrum[..=half]);

        for i in 0..base_time_length {
            fft.waveform[i] = x[self.safe_index[i]] * self.diff_window[i];
        }
        fft.waveform[base_time_length..fft_size].fill(0.0);
        fft.execute();

        for j in 0..=half {
            let m = self.main_spectrum[j];
            let d = fft.spectrum[j];
            self.numerator_i[j] = m[0] * d[1] - m[1] * d[0];
            self.power_spectrum[j] = m[0] * m[0] + m[1] * m[1];
        }
    }
}

fn fix_f0(
    power_spectrum: &[f64],
    numerator_i: &[f64],
    fft_size: usize,
    fs: i32,
    initial_f0: f64,
    number_of_harmonics: usize,
) -> f64 {
    let mut denominator = 0.0;
    let mut numerator = 0.0;
    for i in 0..number_of_harmonics {
        let index = matlab_round(initial_f0 * fft_size as f64 / fs as f64 * (i + 1) as f64)
            .min((fft_size / 2) as i32) as usize;
        let instantaneous_frequency = if power_spectrum[index] == 0.0 {
            0.0
        } else {
            index as f64 * fs as f64 / fft_size as f64
                + numerator_i[index] / power_spectrum[index] * fs as f64 / 2.0 / PI
        };
        let amplitude = power_spectrum[index].sqrt();
        numerator += amplitude * instantaneous_frequency;
        denominator += amplitude * (i + 1) as f64;
    }
    numerator / (denominator + MY_SAFE_GUARD_MINIMUM)
}

fn get_refined_f0(
    x: &[f64],
    fs: i32,
    current_position: f64,
    initial_f0: f64,
    ifreq: &mut InstantaneousFrequency,
) -> f64 {
    if initial_f0 <= FLOOR_F0_STONE_MASK || initial_f0 > fs as f64 / 12.0 {
        return 0.0;
    }

    let half_window_length = (1.5 * fs as f64 / initial_f0 + 1.0) as i32;
    let window_length_in_time = (2.0 * half_window_length as f64 + 1.0) / fs as f64;
    let base_time_length = (half_window_length * 2 + 1) as usize;
    let fft_size = 2.0f64
        .powf(2.0 + ((half_window_length as f64 * 2.0 + 1.0).ln() / LOG2) as i32 as f64)
        as usize;

    ifreq.base_index.clear();
    for i in 0..base_time_length {
        let base_time = (i as i32 - half_window_length) as f64 / fs as f64;
        ifreq
            .base_index
            .push(matlab_round((current_position + base_time) * fs as f64));
    }
    ifreq.analyze(
        x,
        fs as f64,
        current_position,
        window_length_in_time,
        fft_size,
    );

    let power_spectrum = &ifreq.power_spectrum;
    let numerator_i = &ifreq.numerator_i;
    let tentative_f0 = fix_f0(power_spectrum, numerator_i, fft_size, fs, initial_f0, 2);
    let mut mean_f0 = if tentative_f0 <= 0.0 || tentative_f0 > initial_f0 * 2.0 {
        0.0
    } else {
        fix_f0(power_spectrum, numerator_i, fft_size, fs, tentative_f0, 6)
    };

    if (mean_f0 - initial_f0).abs() > initial_f0 * 0.2 {
        mean_f0 = initial_f0;
    }
    mean_f0
}

pub fn stonemask(
    x: &[f64],
    fs: i32,
    temporal_positions: &[f64],
    f0: &[f64],
    refined_f0: &mut [f64],
) {
    let mut ifreq = InstantaneousFrequency::default();
    for i in 0..f0.len() {
        refined_f0[i] = get_refined_f0(x, fs, temporal_positions[i], f0[i], &mut ifreq);
    }
}
