//! WORLD's d4c.cpp (with OpenUtau's world.patch): band aperiodicity estimation.

use super::common::{
    dc_correction, linear_smoothing, nuttall_window, ForwardRealFft, SmoothingScratch,
    FLOOR_F0_D4C, FREQUENCY_INTERVAL, LOG2, MY_SAFE_GUARD_MINIMUM, PI, THRESHOLD, UPPER_LIMIT,
};
use super::matlab::{interp1, matlab_round, Randn};

#[derive(Clone, Copy, Debug)]
pub struct D4COption {
    pub threshold: f64,
}

impl Default for D4COption {
    fn default() -> Self {
        Self {
            threshold: THRESHOLD,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum WindowType {
    Hanning,
    Blackman,
}

struct Workspace {
    randn: Randn,
    smoothing: SmoothingScratch,
    replica: Vec<f64>,
    safe_index: Vec<usize>,
    window: Vec<f64>,
    tmp_real: Vec<f64>,
    tmp_imag: Vec<f64>,
    centroid1: Vec<f64>,
    centroid2: Vec<f64>,
    static_centroid: Vec<f64>,
    smoothed_power_spectrum: Vec<f64>,
    static_group_delay: Vec<f64>,
    smoothed_group_delay: Vec<f64>,
    power_spectrum: Vec<f64>,
    sort_keys: Vec<u64>,
    sort_scratch: Vec<u64>,
}

impl Workspace {
    fn new(fft_size: usize) -> Self {
        let half = fft_size / 2 + 1;
        Self {
            randn: Randn::new(),
            smoothing: SmoothingScratch::default(),
            replica: Vec::new(),
            safe_index: Vec::new(),
            window: Vec::new(),
            tmp_real: vec![0.0; half],
            tmp_imag: vec![0.0; half],
            centroid1: vec![0.0; half],
            centroid2: vec![0.0; half],
            static_centroid: vec![0.0; half],
            smoothed_power_spectrum: vec![0.0; half],
            static_group_delay: vec![0.0; half],
            smoothed_group_delay: vec![0.0; half],
            power_spectrum: vec![0.0; fft_size.max(half)],
            sort_keys: Vec::new(),
            sort_scratch: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn windowed_waveform(
        &mut self,
        x: &[f64],
        fs: i32,
        current_f0: f64,
        current_position: f64,
        window_type: WindowType,
        window_length_ratio: f64,
        waveform: &mut [f64],
    ) {
        let half_window_length = matlab_round(window_length_ratio * fs as f64 / current_f0 / 2.0);
        let window_length = (half_window_length * 2 + 1) as usize;
        self.safe_index.resize(window_length, 0);
        self.window.resize(window_length, 0.0);

        let origin = matlab_round(current_position * fs as f64 + 0.001);
        let x_last = x.len() as i32 - 1;
        for i in 0..window_length {
            let base_index = i as i32 - half_window_length;
            self.safe_index[i] = (origin + base_index).max(0).min(x_last) as usize;
            let position = (2.0 * base_index as f64 / window_length_ratio) / fs as f64;
            self.window[i] = match window_type {
                WindowType::Hanning => 0.5 * (PI * position * current_f0).cos() + 0.5,
                WindowType::Blackman => {
                    0.42 + 0.5 * (PI * position * current_f0).cos()
                        + 0.08 * (PI * position * current_f0 * 2.0).cos()
                }
            };
        }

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
    }

    fn centroid(
        &mut self,
        x: &[f64],
        fs: i32,
        f0: f64,
        fft_size: usize,
        position: f64,
        fft: &mut ForwardRealFft,
        first: bool,
    ) {
        fft.waveform[..fft_size].fill(0.0);
        self.windowed_waveform(
            x,
            fs,
            f0,
            position,
            WindowType::Blackman,
            4.0,
            &mut fft.waveform,
        );
        let limit = (matlab_round(2.0 * fs as f64 / f0) * 2) as usize;
        let mut power = 0.0;
        for i in 0..=limit {
            power += fft.waveform[i] * fft.waveform[i];
        }
        for i in 0..=limit {
            fft.waveform[i] /= power.sqrt();
        }

        fft.execute();
        for i in 0..=fft_size / 2 {
            self.tmp_real[i] = fft.spectrum[i][0];
            self.tmp_imag[i] = fft.spectrum[i][1];
        }

        for i in 0..fft_size {
            fft.waveform[i] *= i as f64 + 1.0;
        }
        fft.execute();
        let centroid = if first {
            &mut self.centroid1
        } else {
            &mut self.centroid2
        };
        for i in 0..=fft_size / 2 {
            centroid[i] =
                fft.spectrum[i][0] * self.tmp_real[i] + self.tmp_imag[i] * fft.spectrum[i][1];
        }
    }

    fn static_centroid(
        &mut self,
        x: &[f64],
        fs: i32,
        f0: f64,
        fft_size: usize,
        position: f64,
        fft: &mut ForwardRealFft,
    ) {
        self.centroid(x, fs, f0, fft_size, position - 0.25 / f0, fft, true);
        self.centroid(x, fs, f0, fft_size, position + 0.25 / f0, fft, false);
        for i in 0..=fft_size / 2 {
            self.static_centroid[i] = self.centroid1[i] + self.centroid2[i];
        }
        dc_correction(
            &mut self.static_centroid,
            f0,
            fs,
            fft_size,
            &mut self.replica,
        );
    }

    fn smoothed_power_spectrum(
        &mut self,
        x: &[f64],
        fs: i32,
        f0: f64,
        fft_size: usize,
        position: f64,
        fft: &mut ForwardRealFft,
    ) {
        fft.waveform[..fft_size].fill(0.0);
        self.windowed_waveform(
            x,
            fs,
            f0,
            position,
            WindowType::Hanning,
            4.0,
            &mut fft.waveform,
        );
        fft.execute();
        for i in 0..=fft_size / 2 {
            let s = fft.spectrum[i];
            self.smoothed_power_spectrum[i] = s[0] * s[0] + s[1] * s[1];
        }
        dc_correction(
            &mut self.smoothed_power_spectrum,
            f0,
            fs,
            fft_size,
            &mut self.replica,
        );
        linear_smoothing(
            &mut self.smoothed_power_spectrum,
            f0,
            fs,
            fft_size,
            &mut self.smoothing,
        );
    }

    fn static_group_delay(&mut self, fs: i32, f0: f64, fft_size: usize) {
        let half = fft_size / 2;
        for i in 0..=half {
            self.static_group_delay[i] = self.static_centroid[i] / self.smoothed_power_spectrum[i];
        }
        linear_smoothing(
            &mut self.static_group_delay,
            f0 / 2.0,
            fs,
            fft_size,
            &mut self.smoothing,
        );
        self.smoothed_group_delay[..=half].copy_from_slice(&self.static_group_delay[..=half]);
        linear_smoothing(
            &mut self.smoothed_group_delay,
            f0,
            fs,
            fft_size,
            &mut self.smoothing,
        );
        for i in 0..=half {
            self.static_group_delay[i] -= self.smoothed_group_delay[i];
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn coarse_aperiodicity(
        &mut self,
        fs: i32,
        fft_size: usize,
        number_of_aperiodicities: usize,
        window: &[f64],
        fft: &mut ForwardRealFft,
        coarse_aperiodicity: &mut [f64],
    ) {
        let window_length = window.len();
        let boundary = matlab_round(fft_size as f64 * 8.0 / window_length as f64) as usize;
        let half_window_length = window_length / 2;
        let half = fft_size / 2;
        fft.waveform[..fft_size].fill(0.0);

        for i in 0..number_of_aperiodicities {
            let center =
                (FREQUENCY_INTERVAL * (i + 1) as f64 * fft_size as f64 / fs as f64) as usize;
            for j in 0..=half_window_length * 2 {
                fft.waveform[j] =
                    self.static_group_delay[center - half_window_length + j] * window[j];
            }
            fft.execute();
            let power_spectrum = &mut self.power_spectrum[..=half];
            for j in 0..=half {
                let s = fft.spectrum[j];
                power_spectrum[j] = s[0] * s[0] + s[1] * s[1];
            }
            sort_ascending(power_spectrum, &mut self.sort_keys, &mut self.sort_scratch);
            for j in 1..=half {
                power_spectrum[j] += power_spectrum[j - 1];
            }
            coarse_aperiodicity[i] =
                10.0 * (power_spectrum[half - boundary - 1] / power_spectrum[half]).log10();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn general_body(
        &mut self,
        x: &[f64],
        fs: i32,
        f0: f64,
        fft_size: usize,
        position: f64,
        number_of_aperiodicities: usize,
        window: &[f64],
        fft: &mut ForwardRealFft,
        coarse_aperiodicity: &mut [f64],
    ) {
        self.static_centroid(x, fs, f0, fft_size, position, fft);
        self.smoothed_power_spectrum(x, fs, f0, fft_size, position, fft);
        for v in &mut self.smoothed_power_spectrum {
            if MY_SAFE_GUARD_MINIMUM > *v {
                *v = MY_SAFE_GUARD_MINIMUM;
            }
        }
        self.static_group_delay(fs, f0, fft_size);
        self.coarse_aperiodicity(
            fs,
            fft_size,
            number_of_aperiodicities,
            window,
            fft,
            coarse_aperiodicity,
        );
        for v in &mut coarse_aperiodicity[..number_of_aperiodicities] {
            let revised = *v + (f0 - 100.0) / 50.0;
            *v = if 0.0 < revised { 0.0 } else { revised };
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn love_train_sub(
        &mut self,
        x: &[f64],
        fs: i32,
        f0: f64,
        position: f64,
        fft_size: usize,
        boundary0: usize,
        boundary1: usize,
        boundary2: usize,
        fft: &mut ForwardRealFft,
    ) -> f64 {
        let window_length = (matlab_round(1.5 * fs as f64 / f0) * 2 + 1) as usize;
        self.windowed_waveform(
            x,
            fs,
            f0,
            position,
            WindowType::Blackman,
            3.0,
            &mut fft.waveform,
        );
        for v in &mut fft.waveform[window_length..fft_size] {
            *v = 0.0;
        }
        fft.execute();

        let power_spectrum = &mut self.power_spectrum;
        for v in &mut power_spectrum[..=boundary0] {
            *v = 0.0;
        }
        for i in boundary0 + 1..fft_size / 2 + 1 {
            let s = fft.spectrum[i];
            power_spectrum[i] = s[0] * s[0] + s[1] * s[1];
        }
        for i in boundary0..=boundary2 {
            power_spectrum[i] += power_spectrum[i - 1];
        }
        power_spectrum[boundary1] / power_spectrum[boundary2]
    }
}

/// Sorts like WORLD's `std::sort` of the power spectrum. Power is never negative, and the bits of
/// non-negative doubles order as the values do, so a radix sort of the bits gives the same array
/// much faster. NaN or a sign bit falls back to a comparison sort.
fn sort_ascending(values: &mut [f64], keys: &mut Vec<u64>, scratch: &mut Vec<u64>) {
    if values.iter().any(|v| v.is_nan() || v.is_sign_negative()) {
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        return;
    }
    keys.clear();
    keys.extend(values.iter().map(|v| v.to_bits()));
    scratch.resize(keys.len(), 0);
    for shift in (0..64).step_by(8) {
        let mut counts = [0usize; 256];
        for &key in keys.iter() {
            counts[(key >> shift) as usize & 0xff] += 1;
        }
        if counts.iter().any(|&count| count == keys.len()) {
            continue;
        }
        let mut offset = 0;
        for count in counts.iter_mut() {
            let bucket_size = *count;
            *count = offset;
            offset += bucket_size;
        }
        for &key in keys.iter() {
            let bucket = &mut counts[(key >> shift) as usize & 0xff];
            scratch[*bucket] = key;
            *bucket += 1;
        }
        std::mem::swap(keys, scratch);
    }
    for (value, &key) in values.iter_mut().zip(keys.iter()) {
        *value = f64::from_bits(key);
    }
}

fn love_train(
    x: &[f64],
    fs: i32,
    f0: &[f64],
    temporal_positions: &[f64],
    aperiodicity0: &mut [f64],
    ws: &mut Workspace,
) {
    let lowest_f0 = 40.0;
    let fft_size =
        2.0f64.powf(1.0 + ((3.0 * fs as f64 / lowest_f0 + 1.0).ln() / LOG2) as i32 as f64) as usize;
    let mut fft = ForwardRealFft::new(fft_size);
    if ws.power_spectrum.len() < fft_size {
        ws.power_spectrum.resize(fft_size, 0.0);
    }

    let boundary0 = (100.0 * fft_size as f64 / fs as f64).ceil() as usize;
    let boundary1 = (4000.0 * fft_size as f64 / fs as f64).ceil() as usize;
    let boundary2 = (7900.0 * fft_size as f64 / fs as f64).ceil() as usize;
    for i in 0..f0.len() {
        if f0[i] == 0.0 {
            aperiodicity0[i] = 0.0;
            continue;
        }
        let current_f0 = if f0[i] > lowest_f0 { f0[i] } else { lowest_f0 };
        aperiodicity0[i] = ws.love_train_sub(
            x,
            fs,
            current_f0,
            temporal_positions[i],
            fft_size,
            boundary0,
            boundary1,
            boundary2,
            &mut fft,
        );
    }
}

/// `aperiodicity` holds `f0.len()` rows of `fft_size / 2 + 1` values, row-major.
#[allow(clippy::too_many_arguments)]
pub fn d4c(
    x: &[f64],
    fs: i32,
    temporal_positions: &[f64],
    f0: &[f64],
    fft_size: usize,
    option: &D4COption,
    aperiodicity: &mut [f64],
) {
    let f0_length = f0.len();
    let ap_size = fft_size / 2 + 1;
    aperiodicity[..f0_length * ap_size].fill(1.0 - MY_SAFE_GUARD_MINIMUM);

    let fft_size_d4c = 2.0f64
        .powf(1.0 + ((4.0 * fs as f64 / FLOOR_F0_D4C + 1.0).ln() / LOG2) as i32 as f64)
        as usize;
    let mut fft = ForwardRealFft::new(fft_size_d4c);
    let mut ws = Workspace::new(fft_size_d4c);

    let half_fs_band = fs as f64 / 2.0 - FREQUENCY_INTERVAL;
    let number_of_aperiodicities = ((if UPPER_LIMIT < half_fs_band {
        UPPER_LIMIT
    } else {
        half_fs_band
    }) / FREQUENCY_INTERVAL) as usize;
    let window_length = (FREQUENCY_INTERVAL * fft_size_d4c as f64 / fs as f64) as usize * 2 + 1;
    let mut window = vec![0.0; window_length];
    nuttall_window(&mut window);

    let mut aperiodicity0 = vec![0.0; f0_length];
    love_train(x, fs, f0, temporal_positions, &mut aperiodicity0, &mut ws);

    let mut coarse_aperiodicity = vec![0.0; number_of_aperiodicities + 2];
    coarse_aperiodicity[0] = -60.0;
    coarse_aperiodicity[number_of_aperiodicities + 1] = -MY_SAFE_GUARD_MINIMUM;
    let mut coarse_frequency_axis = vec![0.0; number_of_aperiodicities + 2];
    for (i, v) in coarse_frequency_axis
        .iter_mut()
        .enumerate()
        .take(number_of_aperiodicities + 1)
    {
        *v = i as f64 * FREQUENCY_INTERVAL;
    }
    coarse_frequency_axis[number_of_aperiodicities + 1] = fs as f64 / 2.0;

    let frequency_axis: Vec<f64> = (0..ap_size)
        .map(|i| i as f64 * fs as f64 / fft_size as f64)
        .collect();
    let mut index = Vec::new();

    for i in 0..f0_length {
        if f0[i] == 0.0 || aperiodicity0[i] <= option.threshold {
            continue;
        }
        let current_f0 = if FLOOR_F0_D4C > f0[i] {
            FLOOR_F0_D4C
        } else {
            f0[i]
        };
        ws.general_body(
            x,
            fs,
            current_f0,
            fft_size_d4c,
            temporal_positions[i],
            number_of_aperiodicities,
            &window,
            &mut fft,
            &mut coarse_aperiodicity[1..],
        );
        let row = &mut aperiodicity[i * ap_size..(i + 1) * ap_size];
        interp1(
            &coarse_frequency_axis,
            &coarse_aperiodicity,
            &frequency_axis,
            row,
            &mut index,
        );
        for v in row.iter_mut() {
            *v = 10.0f64.powf(*v / 20.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparison_sorted(values: &[f64]) -> Vec<f64> {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        sorted
    }

    #[test]
    fn radix_sort_of_power_matches_the_comparison_sort_bit_for_bit() {
        let mut randn = Randn::new();
        let mut values: Vec<f64> = (0..2049).map(|_| (randn.next() * 1e3).powi(2) * 10f64.powi(randn.next() as i32 * 20)).collect();
        values.extend([0.0, 0.0, f64::INFINITY, 1e-300, 1e300, 5e-324]);
        let expected = comparison_sorted(&values);

        sort_ascending(&mut values, &mut Vec::new(), &mut Vec::new());

        assert!(values.iter().zip(&expected).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    #[test]
    fn negative_or_nan_values_fall_back_to_the_comparison_sort() {
        let mut values = vec![3.0, -0.0, f64::NAN, 0.0, -2.0, 1.0];
        let expected = comparison_sorted(&values);

        sort_ascending(&mut values, &mut Vec::new(), &mut Vec::new());

        assert!(values.iter().zip(&expected).all(|(a, b)| a.to_bits() == b.to_bits()));
    }
}
