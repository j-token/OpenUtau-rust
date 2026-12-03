//! WORLD's dio.cpp: F0 estimation by Distributed Inline-filter Operation.

use super::common::{
    get_suitable_fft_size, nuttall_window, CEIL_F0, CUT_OFF, FLOOR_F0, LOG2, MAXIMUM_VALUE,
    MY_SAFE_GUARD_MINIMUM, PI,
};
use super::fft::{Complex, RealFft};
use super::matlab::{decimate, interp1, matlab_round};

#[derive(Clone, Copy, Debug)]
pub struct DioOption {
    pub f0_floor: f64,
    pub f0_ceil: f64,
    pub channels_in_octave: f64,
    pub frame_period: f64,
    pub speed: i32,
    pub allowed_range: f64,
}

impl Default for DioOption {
    fn default() -> Self {
        Self {
            channels_in_octave: 2.0,
            f0_ceil: CEIL_F0,
            f0_floor: FLOOR_F0,
            frame_period: 5.0,
            speed: 1,
            allowed_range: 0.1,
        }
    }
}

pub fn get_samples_for_dio(fs: i32, x_length: usize, frame_period: f64) -> usize {
    (1000.0 * x_length as f64 / fs as f64 / frame_period) as usize + 1
}

/// Zero crossings of one band: `(locations, intervals)` of each kind.
pub(super) struct ZeroCrossings {
    pub negative_interval_locations: Vec<f64>,
    pub negative_intervals: Vec<f64>,
    pub number_of_negatives: usize,
    pub positive_interval_locations: Vec<f64>,
    pub positive_intervals: Vec<f64>,
    pub number_of_positives: usize,
    pub peak_interval_locations: Vec<f64>,
    pub peak_intervals: Vec<f64>,
    pub number_of_peaks: usize,
    pub dip_interval_locations: Vec<f64>,
    pub dip_intervals: Vec<f64>,
    pub number_of_dips: usize,
    edges: Vec<usize>,
}

impl ZeroCrossings {
    pub fn new(maximum_number: usize) -> Self {
        Self {
            negative_interval_locations: vec![0.0; maximum_number],
            negative_intervals: vec![0.0; maximum_number],
            number_of_negatives: 0,
            positive_interval_locations: vec![0.0; maximum_number],
            positive_intervals: vec![0.0; maximum_number],
            number_of_positives: 0,
            peak_interval_locations: vec![0.0; maximum_number],
            peak_intervals: vec![0.0; maximum_number],
            number_of_peaks: 0,
            dip_interval_locations: vec![0.0; maximum_number],
            dip_intervals: vec![0.0; maximum_number],
            number_of_dips: 0,
            edges: Vec::with_capacity(maximum_number),
        }
    }

    /// `GetFourZeroCrossingIntervals`: shared by Dio and Harvest, destroys `filtered_signal`.
    pub fn compute(&mut self, filtered_signal: &mut [f64], y_length: usize, actual_fs: f64) {
        self.number_of_negatives = zero_crossing_engine(
            &filtered_signal[..y_length],
            actual_fs,
            &mut self.edges,
            &mut self.negative_interval_locations,
            &mut self.negative_intervals,
        );

        for v in &mut filtered_signal[..y_length] {
            *v = -*v;
        }
        self.number_of_positives = zero_crossing_engine(
            &filtered_signal[..y_length],
            actual_fs,
            &mut self.edges,
            &mut self.positive_interval_locations,
            &mut self.positive_intervals,
        );

        for i in 0..y_length - 1 {
            filtered_signal[i] -= filtered_signal[i + 1];
        }
        self.number_of_peaks = zero_crossing_engine(
            &filtered_signal[..y_length - 1],
            actual_fs,
            &mut self.edges,
            &mut self.peak_interval_locations,
            &mut self.peak_intervals,
        );

        for v in &mut filtered_signal[..y_length - 1] {
            *v = -*v;
        }
        self.number_of_dips = zero_crossing_engine(
            &filtered_signal[..y_length - 1],
            actual_fs,
            &mut self.edges,
            &mut self.dip_interval_locations,
            &mut self.dip_intervals,
        );
    }

    pub fn has_enough_events(&self) -> bool {
        self.number_of_negatives > 2
            && self.number_of_positives > 2
            && self.number_of_peaks > 2
            && self.number_of_dips > 2
    }

    /// The four interpolated interval contours at `temporal_positions`.
    pub fn interpolate(
        &self,
        temporal_positions: &[f64],
        set: &mut [Vec<f64>; 4],
        index: &mut Vec<usize>,
    ) {
        let n = self.number_of_negatives;
        interp1(
            &self.negative_interval_locations[..n],
            &self.negative_intervals[..n],
            temporal_positions,
            &mut set[0],
            index,
        );
        let n = self.number_of_positives;
        interp1(
            &self.positive_interval_locations[..n],
            &self.positive_intervals[..n],
            temporal_positions,
            &mut set[1],
            index,
        );
        let n = self.number_of_peaks;
        interp1(
            &self.peak_interval_locations[..n],
            &self.peak_intervals[..n],
            temporal_positions,
            &mut set[2],
            index,
        );
        let n = self.number_of_dips;
        interp1(
            &self.dip_interval_locations[..n],
            &self.dip_intervals[..n],
            temporal_positions,
            &mut set[3],
            index,
        );
    }
}

fn zero_crossing_engine(
    filtered_signal: &[f64],
    fs: f64,
    edges: &mut Vec<usize>,
    interval_locations: &mut [f64],
    intervals: &mut [f64],
) -> usize {
    let y_length = filtered_signal.len();
    edges.clear();
    for i in 0..y_length.saturating_sub(1) {
        if 0.0 < filtered_signal[i] && filtered_signal[i + 1] <= 0.0 {
            edges.push(i + 1);
        }
    }
    let count = edges.len();
    if count < 2 {
        return 0;
    }

    let fine_edge = |e: usize| {
        e as f64 - filtered_signal[e - 1] / (filtered_signal[e] - filtered_signal[e - 1])
    };
    let mut previous = fine_edge(edges[0]);
    for i in 0..count - 1 {
        let next = fine_edge(edges[i + 1]);
        intervals[i] = fs / (next - previous);
        interval_locations[i] = (previous + next) / 2.0 / fs;
        previous = next;
    }
    count - 1
}

fn design_low_cut_filter(n: usize, fft_size: usize, low_cut_filter: &mut [f64]) {
    for i in 1..=n {
        low_cut_filter[i - 1] = 0.5 - 0.5 * (i as f64 * 2.0 * PI / (n + 1) as f64).cos();
    }
    for v in &mut low_cut_filter[n..fft_size] {
        *v = 0.0;
    }
    let mut sum_of_amplitude = 0.0;
    for v in &low_cut_filter[..n] {
        sum_of_amplitude += *v;
    }
    for v in &mut low_cut_filter[..n] {
        *v = -*v / sum_of_amplitude;
    }
    let half = (n - 1) / 2;
    for i in 0..half {
        low_cut_filter[fft_size - half + i] = low_cut_filter[i];
    }
    for i in 0..n {
        low_cut_filter[i] = low_cut_filter[i + half];
    }
    low_cut_filter[0] += 1.0;
}

fn get_spectrum_for_estimation(
    x: &[f64],
    y_length: usize,
    actual_fs: f64,
    fft_size: usize,
    decimation_ratio: i32,
    plan: &mut RealFft,
) -> Vec<Complex> {
    let mut y = vec![0.0; fft_size];
    if decimation_ratio != 1 {
        decimate(x, decimation_ratio, &mut y);
    } else {
        y[..x.len()].copy_from_slice(x);
    }

    let mut mean_y = 0.0;
    for v in &y[..y_length] {
        mean_y += *v;
    }
    mean_y /= y_length as f64;
    for v in &mut y[..y_length] {
        *v -= mean_y;
    }
    for v in &mut y[y_length..] {
        *v = 0.0;
    }

    let mut y_spectrum = vec![[0.0; 2]; fft_size];
    plan.forward(&y, &mut y_spectrum);

    let cutoff_in_sample = matlab_round(actual_fs / CUT_OFF) as usize;
    design_low_cut_filter(cutoff_in_sample * 2 + 1, fft_size, &mut y);

    let mut filter_spectrum = vec![[0.0; 2]; fft_size];
    plan.forward(&y, &mut filter_spectrum);

    for i in 0..=fft_size / 2 {
        let tmp =
            y_spectrum[i][0] * filter_spectrum[i][0] - y_spectrum[i][1] * filter_spectrum[i][1];
        y_spectrum[i][1] =
            y_spectrum[i][0] * filter_spectrum[i][1] + y_spectrum[i][1] * filter_spectrum[i][0];
        y_spectrum[i][0] = tmp;
    }
    y_spectrum
}

/// The convolution of `y_spectrum` with `filter`, compensated by `index_bias` samples.
/// Shared by Dio and Harvest, including the mirrored writes that overwrite bin `n/2 - 1`
/// with bin `n/2` in the C code: the inverse transform only reads bins `0..=n/2`.
pub(super) fn convolve_and_shift(
    filter: &[f64],
    y_spectrum: &[Complex],
    plan: &mut RealFft,
    filter_spectrum: &mut [Complex],
    index_bias: usize,
    y_length: usize,
    filtered_signal: &mut [f64],
) {
    let fft_size = plan.size();
    plan.forward(filter, filter_spectrum);

    let tmp = y_spectrum[0][0] * filter_spectrum[0][0] - y_spectrum[0][1] * filter_spectrum[0][1];
    filter_spectrum[0][1] =
        y_spectrum[0][0] * filter_spectrum[0][1] + y_spectrum[0][1] * filter_spectrum[0][0];
    filter_spectrum[0][0] = tmp;
    for i in 1..=fft_size / 2 {
        let tmp =
            y_spectrum[i][0] * filter_spectrum[i][0] - y_spectrum[i][1] * filter_spectrum[i][1];
        filter_spectrum[i][1] =
            y_spectrum[i][0] * filter_spectrum[i][1] + y_spectrum[i][1] * filter_spectrum[i][0];
        filter_spectrum[i][0] = tmp;
        filter_spectrum[fft_size - i - 1] = filter_spectrum[i];
    }

    plan.backward(filter_spectrum, filtered_signal);
    for i in 0..y_length {
        filtered_signal[i] = filtered_signal[i + index_bias];
    }
}

struct BandWorkspace {
    plan: RealFft,
    filter: Vec<f64>,
    filter_spectrum: Vec<Complex>,
    filtered_signal: Vec<f64>,
    zero_crossings: ZeroCrossings,
    interpolated: [Vec<f64>; 4],
    index: Vec<usize>,
}

#[allow(clippy::too_many_arguments)]
fn get_f0_candidate_from_raw_event(
    boundary_f0: f64,
    fs: f64,
    y_spectrum: &[Complex],
    y_length: usize,
    f0_floor: f64,
    f0_ceil: f64,
    temporal_positions: &[f64],
    ws: &mut BandWorkspace,
    f0_score: &mut [f64],
    f0_candidate: &mut [f64],
) {
    let fft_size = ws.plan.size();
    let half_average_length = matlab_round(fs / boundary_f0 / 2.0) as usize;
    nuttall_window(&mut ws.filter[..half_average_length * 4]);
    for v in &mut ws.filter[half_average_length * 4..fft_size] {
        *v = 0.0;
    }
    convolve_and_shift(
        &ws.filter,
        y_spectrum,
        &mut ws.plan,
        &mut ws.filter_spectrum,
        half_average_length * 2,
        y_length,
        &mut ws.filtered_signal,
    );

    ws.zero_crossings
        .compute(&mut ws.filtered_signal, y_length, fs);

    let f0_length = temporal_positions.len();
    if !ws.zero_crossings.has_enough_events() {
        for i in 0..f0_length {
            f0_score[i] = MAXIMUM_VALUE;
            f0_candidate[i] = 0.0;
        }
        return;
    }

    ws.zero_crossings
        .interpolate(temporal_positions, &mut ws.interpolated, &mut ws.index);
    let set = &ws.interpolated;
    for i in 0..f0_length {
        f0_candidate[i] = (set[0][i] + set[1][i] + set[2][i] + set[3][i]) / 4.0;
        let c = f0_candidate[i];
        f0_score[i] = (((set[0][i] - c) * (set[0][i] - c)
            + (set[1][i] - c) * (set[1][i] - c)
            + (set[2][i] - c) * (set[2][i] - c)
            + (set[3][i] - c) * (set[3][i] - c))
            / 3.0)
            .sqrt();
        if c > boundary_f0 || c < boundary_f0 / 2.0 || c > f0_ceil || c < f0_floor {
            f0_candidate[i] = 0.0;
            f0_score[i] = MAXIMUM_VALUE;
        }
    }
}

fn fix_step1(
    best_f0_contour: &[f64],
    voice_range_minimum: usize,
    allowed_range: f64,
    f0_step1: &mut [f64],
) {
    let f0_length = best_f0_contour.len();
    let mut f0_base = vec![0.0; f0_length];
    f0_base[voice_range_minimum..f0_length - voice_range_minimum]
        .copy_from_slice(&best_f0_contour[voice_range_minimum..f0_length - voice_range_minimum]);

    for v in &mut f0_step1[..voice_range_minimum] {
        *v = 0.0;
    }
    for i in voice_range_minimum..f0_length {
        let jump = ((f0_base[i] - f0_base[i - 1]) / (MY_SAFE_GUARD_MINIMUM + f0_base[i])).abs();
        f0_step1[i] = if jump < allowed_range {
            f0_base[i]
        } else {
            0.0
        };
    }
}

fn fix_step2(f0_step1: &[f64], voice_range_minimum: usize, f0_step2: &mut [f64]) {
    let f0_length = f0_step1.len();
    f0_step2.copy_from_slice(f0_step1);
    let center = (voice_range_minimum - 1) / 2;
    for i in center..f0_length - center {
        if f0_step1[i - center..=i + center].iter().any(|&v| v == 0.0) {
            f0_step2[i] = 0.0;
        }
    }
}

fn select_best_f0(
    current_f0: f64,
    past_f0: f64,
    f0_candidates: &[Vec<f64>],
    target_index: usize,
    allowed_range: f64,
) -> f64 {
    let reference_f0 = (current_f0 * 3.0 - past_f0) / 2.0;
    let mut minimum_error = (reference_f0 - f0_candidates[0][target_index]).abs();
    let mut best_f0 = f0_candidates[0][target_index];
    for candidates in &f0_candidates[1..] {
        let current_error = (reference_f0 - candidates[target_index]).abs();
        if current_error < minimum_error {
            minimum_error = current_error;
            best_f0 = candidates[target_index];
        }
    }
    if (1.0 - best_f0 / reference_f0).abs() > allowed_range {
        return 0.0;
    }
    best_f0
}

fn fix_f0_contour(
    frame_period: f64,
    f0_candidates: &[Vec<f64>],
    best_f0_contour: &[f64],
    f0_floor: f64,
    allowed_range: f64,
    fixed_f0_contour: &mut [f64],
) {
    let f0_length = best_f0_contour.len();
    let voice_range_minimum = (0.5 + 1000.0 / frame_period / f0_floor) as usize * 2 + 1;
    if f0_length <= voice_range_minimum {
        return;
    }

    let mut f0_tmp1 = vec![0.0; f0_length];
    let mut f0_tmp2 = vec![0.0; f0_length];
    fix_step1(
        best_f0_contour,
        voice_range_minimum,
        allowed_range,
        &mut f0_tmp1,
    );
    fix_step2(&f0_tmp1, voice_range_minimum, &mut f0_tmp2);

    let mut positive_index = Vec::new();
    let mut negative_index = Vec::new();
    for i in 1..f0_length {
        if f0_tmp2[i] == 0.0 && f0_tmp2[i - 1] != 0.0 {
            negative_index.push(i - 1);
        } else if f0_tmp2[i - 1] == 0.0 && f0_tmp2[i] != 0.0 {
            positive_index.push(i);
        }
    }

    let f0_step3 = &mut f0_tmp1;
    f0_step3.copy_from_slice(&f0_tmp2);
    for i in 0..negative_index.len() {
        let limit = if i == negative_index.len() - 1 {
            f0_length - 1
        } else {
            negative_index[i + 1]
        };
        for j in negative_index[i]..limit {
            f0_step3[j + 1] = select_best_f0(
                f0_step3[j],
                f0_step3[j - 1],
                f0_candidates,
                j + 1,
                allowed_range,
            );
            if f0_step3[j + 1] == 0.0 {
                break;
            }
        }
    }

    let f0_step4 = fixed_f0_contour;
    f0_step4.copy_from_slice(f0_step3);
    for i in (0..positive_index.len()).rev() {
        let limit = if i == 0 { 1 } else { positive_index[i - 1] };
        let mut j = positive_index[i];
        while j > limit {
            f0_step4[j - 1] = select_best_f0(
                f0_step4[j],
                f0_step4[j + 1],
                f0_candidates,
                j - 1,
                allowed_range,
            );
            if f0_step4[j - 1] == 0.0 {
                break;
            }
            j -= 1;
        }
    }
}

/// Writes `get_samples_for_dio` frames into `temporal_positions` and `f0`. Frames that the
/// post-processing does not reach keep the values `f0` held, as in WORLD.
pub fn dio(x: &[f64], fs: i32, option: &DioOption, temporal_positions: &mut [f64], f0: &mut [f64]) {
    let x_length = x.len();
    let number_of_bands =
        1 + ((option.f0_ceil / option.f0_floor).ln() / LOG2 * option.channels_in_octave) as usize;
    let boundary_f0_list: Vec<f64> = (0..number_of_bands)
        .map(|i| option.f0_floor * 2.0f64.powf((i + 1) as f64 / option.channels_in_octave))
        .collect();

    let decimation_ratio = option.speed.min(12).max(1);
    let y_length = 1 + x_length / decimation_ratio as usize;
    let actual_fs = fs as f64 / decimation_ratio as f64;
    let fft_size = get_suitable_fft_size(
        y_length as i32
            + matlab_round(actual_fs / CUT_OFF) * 2
            + 1
            + 4 * (1.0 + actual_fs / boundary_f0_list[0] / 2.0) as i32,
    );

    let mut plan = RealFft::new(fft_size);
    let y_spectrum = get_spectrum_for_estimation(
        x,
        y_length,
        actual_fs,
        fft_size,
        decimation_ratio,
        &mut plan,
    );

    let f0_length = get_samples_for_dio(fs, x_length, option.frame_period);
    for (i, t) in temporal_positions[..f0_length].iter_mut().enumerate() {
        *t = i as f64 * option.frame_period / 1000.0;
    }

    let mut ws = BandWorkspace {
        plan,
        filter: vec![0.0; fft_size],
        filter_spectrum: vec![[0.0; 2]; fft_size],
        filtered_signal: vec![0.0; fft_size],
        zero_crossings: ZeroCrossings::new(y_length),
        interpolated: std::array::from_fn(|_| vec![0.0; f0_length]),
        index: Vec::new(),
    };
    let mut f0_candidates = vec![vec![0.0; f0_length]; number_of_bands];
    let mut f0_scores = vec![vec![0.0; f0_length]; number_of_bands];
    let mut f0_candidate = vec![0.0; f0_length];
    let mut f0_score = vec![0.0; f0_length];
    for i in 0..number_of_bands {
        get_f0_candidate_from_raw_event(
            boundary_f0_list[i],
            actual_fs,
            &y_spectrum,
            y_length,
            option.f0_floor,
            option.f0_ceil,
            &temporal_positions[..f0_length],
            &mut ws,
            &mut f0_score,
            &mut f0_candidate,
        );
        for j in 0..f0_length {
            f0_scores[i][j] = f0_score[j] / (f0_candidate[j] + MY_SAFE_GUARD_MINIMUM);
            f0_candidates[i][j] = f0_candidate[j];
        }
    }

    let mut best_f0_contour = vec![0.0; f0_length];
    for i in 0..f0_length {
        let mut tmp = f0_scores[0][i];
        best_f0_contour[i] = f0_candidates[0][i];
        for j in 1..number_of_bands {
            if tmp > f0_scores[j][i] {
                tmp = f0_scores[j][i];
                best_f0_contour[i] = f0_candidates[j][i];
            }
        }
    }

    fix_f0_contour(
        option.frame_period,
        &f0_candidates,
        &best_f0_contour,
        option.f0_floor,
        option.allowed_range,
        &mut f0[..f0_length],
    );
}
