//! WORLD's cheaptrick.cpp: spectral envelope estimation.

use super::common::{
    dc_correction, linear_smoothing, ForwardRealFft, InverseRealFft, SmoothingScratch, DEFAULT_F0,
    EPS, FLOOR_F0, LOG2, MY_SAFE_GUARD_MINIMUM, PI,
};
use super::matlab::{matlab_round, Randn};

#[derive(Clone, Copy, Debug)]
pub struct CheapTrickOption {
    pub q1: f64,
    pub f0_floor: f64,
    pub fft_size: usize,
}

impl CheapTrickOption {
    pub fn new(fs: i32) -> Self {
        let mut option = Self {
            q1: -0.15,
            f0_floor: FLOOR_F0,
            fft_size: 0,
        };
        option.fft_size = get_fft_size_for_cheaptrick(fs, &option);
        option
    }
}

pub fn get_fft_size_for_cheaptrick(fs: i32, option: &CheapTrickOption) -> usize {
    2.0f64.powf(1.0 + ((3.0 * fs as f64 / option.f0_floor + 1.0).ln() / LOG2) as i32 as f64)
        as usize
}

pub fn get_f0_floor_for_cheaptrick(fs: i32, fft_size: usize) -> f64 {
    3.0 * fs as f64 / (fft_size as f64 - 3.0)
}

struct Workspace {
    forward: ForwardRealFft,
    inverse: InverseRealFft,
    randn: Randn,
    smoothing: SmoothingScratch,
    replica: Vec<f64>,
    safe_index: Vec<usize>,
    window: Vec<f64>,
    smoothing_lifter: Vec<f64>,
    compensation_lifter: Vec<f64>,
}

impl Workspace {
    fn windowed_waveform(
        &mut self,
        x: &[f64],
        fs: i32,
        current_f0: f64,
        current_position: f64,
    ) -> usize {
        let half_window_length = matlab_round(1.5 * fs as f64 / current_f0);
        let window_length = (half_window_length * 2 + 1) as usize;
        self.safe_index.resize(window_length, 0);
        self.window.resize(window_length, 0.0);

        let origin = matlab_round(current_position * fs as f64 + 0.001);
        let x_last = x.len() as i32 - 1;
        let mut average = 0.0;
        for i in 0..window_length {
            let base_index = i as i32 - half_window_length;
            self.safe_index[i] = (origin + base_index).max(0).min(x_last) as usize;
            let position = base_index as f64 / 1.5 / fs as f64;
            self.window[i] = 0.5 * (PI * position * current_f0).cos() + 0.5;
            average += self.window[i] * self.window[i];
        }
        let average = average.sqrt();
        for w in &mut self.window {
            *w /= average;
        }

        let waveform = &mut self.forward.waveform;
        for i in 0..window_length {
            waveform[i] =
                x[self.safe_index[i]] * self.window[i] + self.randn.next() * MY_SAFE_GUARD_MINIMUM;
        }
        let mut tmp_weight1 = 0.0;
        let mut tmp_weight2 = 0.0;
        for i in 0..window_length {
            tmp_weight1 += waveform[i];
            tmp_weight2 += self.window[i];
        }
        let weighting_coefficient = tmp_weight1 / tmp_weight2;
        for i in 0..window_length {
            waveform[i] -= self.window[i] * weighting_coefficient;
        }
        window_length
    }

    fn power_spectrum(&mut self, fs: i32, f0: f64, fft_size: usize) {
        let half_window_length = matlab_round(1.5 * fs as f64 / f0);
        for v in &mut self.forward.waveform[(half_window_length * 2 + 1) as usize..fft_size] {
            *v = 0.0;
        }
        self.forward.execute();
        for i in 0..=fft_size / 2 {
            let s = self.forward.spectrum[i];
            self.forward.waveform[i] = s[0] * s[0] + s[1] * s[1];
        }
        dc_correction(
            &mut self.forward.waveform,
            f0,
            fs,
            fft_size,
            &mut self.replica,
        );
    }

    fn smoothing_with_recovery(
        &mut self,
        f0: f64,
        fs: i32,
        fft_size: usize,
        q1: f64,
        envelope: &mut [f64],
    ) {
        let half = fft_size / 2;
        self.smoothing_lifter.resize(fft_size, 0.0);
        self.compensation_lifter.resize(fft_size, 0.0);
        self.smoothing_lifter[0] = 1.0;
        self.compensation_lifter[0] = (1.0 - 2.0 * q1) + 2.0 * q1;
        for i in 1..=half {
            let quefrency = i as f64 / fs as f64;
            self.smoothing_lifter[i] = (PI * f0 * quefrency).sin() / (PI * f0 * quefrency);
            self.compensation_lifter[i] =
                (1.0 - 2.0 * q1) + 2.0 * q1 * (2.0 * PI * quefrency * f0).cos();
        }

        let waveform = &mut self.forward.waveform;
        for v in &mut waveform[..=half] {
            *v = v.ln();
        }
        for i in 1..half {
            waveform[fft_size - i] = waveform[i];
        }
        self.forward.execute();

        for i in 0..=half {
            self.inverse.spectrum[i] = [
                self.forward.spectrum[i][0]
                    * self.smoothing_lifter[i]
                    * self.compensation_lifter[i]
                    / fft_size as f64,
                0.0,
            ];
        }
        self.inverse.execute();

        for i in 0..=half {
            envelope[i] = self.inverse.waveform[i].exp();
        }
    }

    fn general_body(
        &mut self,
        x: &[f64],
        fs: i32,
        f0: f64,
        fft_size: usize,
        position: f64,
        q1: f64,
        envelope: &mut [f64],
    ) {
        self.windowed_waveform(x, fs, f0, position);
        self.power_spectrum(fs, f0, fft_size);
        linear_smoothing(
            &mut self.forward.waveform,
            f0 * 2.0 / 3.0,
            fs,
            fft_size,
            &mut self.smoothing,
        );
        for v in &mut self.forward.waveform[..=fft_size / 2] {
            *v += self.randn.next().abs() * EPS;
        }
        self.smoothing_with_recovery(f0, fs, fft_size, q1, envelope);
    }
}

/// `spectrogram` holds `f0.len()` rows of `option.fft_size / 2 + 1` values, row-major.
pub fn cheaptrick(
    x: &[f64],
    fs: i32,
    temporal_positions: &[f64],
    f0: &[f64],
    option: &CheapTrickOption,
    spectrogram: &mut [f64],
) {
    let fft_size = option.fft_size;
    let sp_size = fft_size / 2 + 1;
    let f0_floor = get_f0_floor_for_cheaptrick(fs, fft_size);
    let mut ws = Workspace {
        forward: ForwardRealFft::new(fft_size),
        inverse: InverseRealFft::new(fft_size),
        randn: Randn::new(),
        smoothing: SmoothingScratch::default(),
        replica: Vec::new(),
        safe_index: Vec::new(),
        window: Vec::new(),
        smoothing_lifter: Vec::new(),
        compensation_lifter: Vec::new(),
    };
    for i in 0..f0.len() {
        let current_f0 = if f0[i] <= f0_floor { DEFAULT_F0 } else { f0[i] };
        let row = &mut spectrogram[i * sp_size..(i + 1) * sp_size];
        ws.general_body(
            x,
            fs,
            current_f0,
            fft_size,
            temporal_positions[i],
            option.q1,
            row,
        );
    }
}
