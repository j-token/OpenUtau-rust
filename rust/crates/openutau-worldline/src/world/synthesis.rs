//! WORLD's synthesis.cpp with OpenUtau's world.patch: per-frame tension coefficients on the
//! periodic spectrum and per-frame breathiness / voicing gains.

use super::common::{
    get_safe_aperiodicity, ForwardRealFft, InverseRealFft, MinimumPhaseAnalysis, DEFAULT_F0,
    MY_SAFE_GUARD_MINIMUM, PI,
};
use super::matlab::{fftshift, interp1, Randn};

/// Spectra are row-major, one row of `fft_size / 2 + 1` values per frame.
pub struct SynthesisInput<'a> {
    pub f0: &'a [f64],
    pub spectrogram: &'a [f64],
    pub aperiodicity: &'a [f64],
    pub fft_size: usize,
    /// Milliseconds.
    pub frame_period: f64,
    pub fs: i32,
    /// Gain on the periodic power spectrum, 1 = unmodified, same layout as the spectrogram.
    pub tension: &'a [f64],
    pub breathiness: &'a [f64],
    pub voicing: &'a [f64],
}

struct Workspace {
    fft_size: usize,
    randn: Randn,
    minimum_phase: MinimumPhaseAnalysis,
    inverse_real_fft: InverseRealFft,
    forward_real_fft: ForwardRealFft,
    dc_remover: Vec<f64>,
    spectral_envelope: Vec<f64>,
    aperiodic_ratio: Vec<f64>,
    periodic_response: Vec<f64>,
    aperiodic_response: Vec<f64>,
}

impl Workspace {
    fn interpolation_frames(
        current_time: f64,
        frame_period: f64,
        f0_length: usize,
    ) -> (usize, usize, f64) {
        let last = f0_length as i32 - 1;
        let floor = last.min((current_time / frame_period).floor() as i32);
        let ceil = last.min((current_time / frame_period).ceil() as i32);
        let interpolation = current_time / frame_period - floor as f64;
        (floor as usize, ceil as usize, interpolation)
    }

    fn spectral_envelope(&mut self, current_time: f64, frame_period: f64, input: &SynthesisInput) {
        let sp_size = self.fft_size / 2 + 1;
        let (floor, ceil, interpolation) =
            Self::interpolation_frames(current_time, frame_period, input.f0.len());
        let row_floor = &input.spectrogram[floor * sp_size..(floor + 1) * sp_size];
        if floor == ceil {
            for i in 0..sp_size {
                self.spectral_envelope[i] = row_floor[i].abs();
            }
        } else {
            let row_ceil = &input.spectrogram[ceil * sp_size..(ceil + 1) * sp_size];
            for i in 0..sp_size {
                self.spectral_envelope[i] =
                    (1.0 - interpolation) * row_floor[i].abs() + interpolation * row_ceil[i].abs();
            }
        }

        let row_floor = &input.aperiodicity[floor * sp_size..(floor + 1) * sp_size];
        if floor == ceil {
            for i in 0..sp_size {
                self.aperiodic_ratio[i] = get_safe_aperiodicity(row_floor[i]).powf(2.0);
            }
        } else {
            let row_ceil = &input.aperiodicity[ceil * sp_size..(ceil + 1) * sp_size];
            for i in 0..sp_size {
                self.aperiodic_ratio[i] = ((1.0 - interpolation)
                    * get_safe_aperiodicity(row_floor[i])
                    + interpolation * get_safe_aperiodicity(row_ceil[i]))
                .powf(2.0);
            }
        }
    }

    fn periodic_response(
        &mut self,
        current_vuv: f64,
        fractional_time_shift: f64,
        fs: i32,
        tension: &[f64],
    ) {
        let fft_size = self.fft_size;
        if current_vuv <= 0.5 || self.aperiodic_ratio[0] > 0.999 {
            self.periodic_response.fill(0.0);
            return;
        }

        for i in 0..=fft_size / 2 {
            self.minimum_phase.log_spectrum[i] =
                (self.spectral_envelope[i] * (1.0 - self.aperiodic_ratio[i]) * tension[i]
                    + MY_SAFE_GUARD_MINIMUM)
                    .ln()
                    / 2.0;
        }
        self.minimum_phase.get_minimum_phase_spectrum();

        let coefficient = 2.0 * PI * fractional_time_shift * fs as f64 / fft_size as f64;
        for i in 0..=fft_size / 2 {
            let [re, im] = self.minimum_phase.minimum_phase_spectrum[i];
            let re2 = (coefficient * i as f64).cos();
            let im2 = (1.0 - re2 * re2).sqrt();
            self.inverse_real_fft.spectrum[i] = [re * re2 + im * im2, im * re2 - re * im2];
        }

        self.inverse_real_fft.execute();
        fftshift(&self.inverse_real_fft.waveform, &mut self.periodic_response);

        let mut dc_component = 0.0;
        for v in &self.periodic_response[fft_size / 2..fft_size] {
            dc_component += *v;
        }
        for i in 0..fft_size / 2 {
            self.periodic_response[i] = -dc_component * self.dc_remover[i];
        }
        for i in fft_size / 2..fft_size {
            self.periodic_response[i] -= dc_component * self.dc_remover[i];
        }
    }

    fn aperiodic_response(&mut self, noise_size: usize, current_vuv: f64) {
        let fft_size = self.fft_size;
        let waveform = &mut self.forward_real_fft.waveform;
        let mut average = 0.0;
        for v in &mut waveform[..noise_size] {
            *v = self.randn.next();
            average += *v;
        }
        average /= noise_size as f64;
        for v in &mut waveform[..noise_size] {
            *v -= average;
        }
        waveform[noise_size..fft_size].fill(0.0);
        self.forward_real_fft.execute();

        if current_vuv != 0.0 {
            for i in 0..=fft_size / 2 {
                self.minimum_phase.log_spectrum[i] =
                    (self.spectral_envelope[i] * self.aperiodic_ratio[i]).ln() / 2.0;
            }
        } else {
            for i in 0..=fft_size / 2 {
                self.minimum_phase.log_spectrum[i] = self.spectral_envelope[i].ln() / 2.0;
            }
        }
        self.minimum_phase.get_minimum_phase_spectrum();

        for i in 0..=fft_size / 2 {
            let m = self.minimum_phase.minimum_phase_spectrum[i];
            let n = self.forward_real_fft.spectrum[i];
            self.inverse_real_fft.spectrum[i] =
                [m[0] * n[0] - m[1] * n[1], m[0] * n[1] + m[1] * n[0]];
        }
        self.inverse_real_fft.execute();
        fftshift(
            &self.inverse_real_fft.waveform,
            &mut self.aperiodic_response,
        );
    }
}

fn dc_remover(fft_size: usize) -> Vec<f64> {
    let mut dc_remover = vec![0.0; fft_size];
    let mut dc_component = 0.0;
    for i in 0..fft_size / 2 {
        dc_remover[i] = 0.5 - 0.5 * (2.0 * PI * (i as f64 + 1.0) / (1.0 + fft_size as f64)).cos();
        dc_remover[fft_size - i - 1] = dc_remover[i];
        dc_component += dc_remover[i] * 2.0;
    }
    for i in 0..fft_size / 2 {
        dc_remover[i] /= dc_component;
        dc_remover[fft_size - i - 1] = dc_remover[i];
    }
    dc_remover
}

/// `GetTimeBase`: pulse positions (sample index and fractional shift in seconds) and the
/// voiced flag per sample.
struct TimeBase {
    pulse_locations_index: Vec<usize>,
    pulse_locations_time_shift: Vec<f64>,
    interpolated_vuv: Vec<f64>,
}

fn time_base(
    f0: &[f64],
    fs: i32,
    frame_period_s: f64,
    y_length: usize,
    lowest_f0: f64,
) -> TimeBase {
    let f0_length = f0.len();
    let time_axis: Vec<f64> = (0..y_length).map(|i| i as f64 / fs as f64).collect();
    let mut coarse_time_axis = vec![0.0; f0_length + 1];
    let mut coarse_f0 = vec![0.0; f0_length + 1];
    let mut coarse_vuv = vec![0.0; f0_length + 1];
    for i in 0..f0_length {
        coarse_time_axis[i] = i as f64 * frame_period_s;
        coarse_f0[i] = if f0[i] < lowest_f0 { 0.0 } else { f0[i] };
        coarse_vuv[i] = if coarse_f0[i] == 0.0 { 0.0 } else { 1.0 };
    }
    // WORLD reads frame -1 when there is a single frame; frame 0 stands in for it here.
    let before_last = f0_length.saturating_sub(2);
    coarse_time_axis[f0_length] = f0_length as f64 * frame_period_s;
    coarse_f0[f0_length] = coarse_f0[f0_length - 1] * 2.0 - coarse_f0[before_last];
    coarse_vuv[f0_length] = coarse_vuv[f0_length - 1] * 2.0 - coarse_vuv[before_last];

    let mut index = Vec::new();
    let mut interpolated_f0 = vec![0.0; y_length];
    let mut interpolated_vuv = vec![0.0; y_length];
    interp1(
        &coarse_time_axis,
        &coarse_f0,
        &time_axis,
        &mut interpolated_f0,
        &mut index,
    );
    interp1(
        &coarse_time_axis,
        &coarse_vuv,
        &time_axis,
        &mut interpolated_vuv,
        &mut index,
    );
    for i in 0..y_length {
        interpolated_vuv[i] = if interpolated_vuv[i] > 0.5 { 1.0 } else { 0.0 };
        if interpolated_vuv[i] == 0.0 {
            interpolated_f0[i] = DEFAULT_F0;
        }
    }

    let two_pi = 2.0 * PI;
    let mut pulse_locations_index = Vec::new();
    let mut pulse_locations_time_shift = Vec::new();
    let mut total_phase = two_pi * interpolated_f0[0] / fs as f64;
    let mut previous_wrap = total_phase % two_pi;
    for i in 1..y_length {
        total_phase += two_pi * interpolated_f0[i] / fs as f64;
        let wrap = total_phase % two_pi;
        if (wrap - previous_wrap).abs() > PI {
            let y1 = previous_wrap - two_pi;
            let y2 = wrap;
            let x = -y1 / (y2 - y1);
            pulse_locations_index.push(i - 1);
            pulse_locations_time_shift.push(x / fs as f64);
        }
        previous_wrap = wrap;
    }

    TimeBase {
        pulse_locations_index,
        pulse_locations_time_shift,
        interpolated_vuv,
    }
}

pub fn synthesis(input: &SynthesisInput, y: &mut [f64]) {
    let fft_size = input.fft_size;
    let fs = input.fs;
    let f0_length = input.f0.len();
    let sp_size = fft_size / 2 + 1;
    let y_length = y.len();
    y.fill(0.0);

    let lowest_f0 = (fs / fft_size as i32) as f64 + 1.0;
    let frame_period = input.frame_period / 1000.0;
    let time_base = time_base(input.f0, fs, frame_period, y_length, lowest_f0);

    let mut ws = Workspace {
        fft_size,
        randn: Randn::new(),
        minimum_phase: MinimumPhaseAnalysis::new(fft_size),
        inverse_real_fft: InverseRealFft::new(fft_size),
        forward_real_fft: ForwardRealFft::new(fft_size),
        dc_remover: dc_remover(fft_size),
        spectral_envelope: vec![0.0; fft_size],
        aperiodic_ratio: vec![0.0; fft_size],
        periodic_response: vec![0.0; fft_size],
        aperiodic_response: vec![0.0; fft_size],
    };

    let pulses = &time_base.pulse_locations_index;
    let number_of_pulses = pulses.len();
    for i in 0..number_of_pulses {
        let pulse = pulses[i];
        let noise_size = pulses[(i + 1).min(number_of_pulses - 1)] - pulse;
        let frame_index = ((pulse as f64 / fs as f64 / frame_period) as usize).min(f0_length - 1);
        let current_time = pulse as f64 / fs as f64;
        let current_vuv = time_base.interpolated_vuv[pulse];

        ws.spectral_envelope(current_time, frame_period, input);
        let tension = &input.tension[frame_index * sp_size..(frame_index + 1) * sp_size];
        ws.periodic_response(
            current_vuv,
            time_base.pulse_locations_time_shift[i],
            fs,
            tension,
        );
        ws.aperiodic_response(noise_size, current_vuv);

        let sqrt_noise_size = (noise_size as f64).sqrt();
        let voicing = input.voicing[frame_index];
        let breathiness = input.breathiness[frame_index];
        let offset = pulse as isize - fft_size as isize / 2 + 1;
        let lower_limit = (-offset).max(0) as usize;
        let upper_limit = (fft_size as isize).min(y_length as isize - offset).max(0) as usize;
        for j in lower_limit..upper_limit {
            let response = (ws.periodic_response[j] * voicing * sqrt_noise_size
                + ws.aperiodic_response[j] * breathiness)
                / fft_size as f64;
            y[(j as isize + offset) as usize] += response;
        }
    }
}
