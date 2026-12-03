//! WORLD's harvest.cpp: F0 estimation by Harvest.

use super::common::{
    get_suitable_fft_size, nuttall_window, CEIL_F0, FLOOR_F0, LOG2, MY_SAFE_GUARD_MINIMUM, PI,
};
use super::dio::{convolve_and_shift, ZeroCrossings};
use super::fft::{Complex, RealFft};
use super::matlab::{decimate, matlab_round};
use super::stonemask::InstantaneousFrequency;

#[derive(Clone, Copy, Debug)]
pub struct HarvestOption {
    pub f0_floor: f64,
    pub f0_ceil: f64,
    pub frame_period: f64,
}

impl Default for HarvestOption {
    fn default() -> Self {
        Self {
            f0_ceil: CEIL_F0,
            f0_floor: FLOOR_F0,
            frame_period: 5.0,
        }
    }
}

pub fn get_samples_for_harvest(fs: i32, x_length: usize, frame_period: f64) -> usize {
    (1000.0 * x_length as f64 / fs as f64 / frame_period) as usize + 1
}

fn get_waveform_and_spectrum(
    x: &[f64],
    y_length: usize,
    fft_size: usize,
    decimation_ratio: i32,
    plan: &mut RealFft,
) -> (Vec<f64>, Vec<Complex>) {
    let x_length = x.len();
    let mut y = vec![0.0; fft_size];
    if decimation_ratio == 1 {
        y[..x_length].copy_from_slice(x);
    } else {
        let ratio = decimation_ratio as usize;
        let lag = ((140.0 / decimation_ratio as f64).ceil() * decimation_ratio as f64) as usize;
        let new_x_length = x_length + lag * 2;
        let mut new_y = vec![0.0; new_x_length];
        let mut new_x = vec![0.0; new_x_length];
        new_x[..lag].fill(x[0]);
        new_x[lag..lag + x_length].copy_from_slice(x);
        new_x[lag + x_length..].fill(x[x_length - 1]);
        decimate(&new_x, decimation_ratio, &mut new_y);
        y[..y_length].copy_from_slice(&new_y[lag / ratio..lag / ratio + y_length]);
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
    (y, y_spectrum)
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
    f0_candidate: &mut [f64],
) {
    let fft_size = ws.plan.size();
    let filter_length_half = matlab_round(fs / boundary_f0 * 2.0);
    let filter_length = (filter_length_half * 2 + 1) as usize;
    nuttall_window(&mut ws.filter[..filter_length]);
    for i in -filter_length_half..=filter_length_half {
        ws.filter[(i + filter_length_half) as usize] *=
            (2.0 * PI * boundary_f0 * i as f64 / fs).cos();
    }
    ws.filter[filter_length..fft_size].fill(0.0);
    convolve_and_shift(
        &ws.filter,
        y_spectrum,
        &mut ws.plan,
        &mut ws.filter_spectrum,
        (filter_length_half + 1) as usize,
        y_length,
        &mut ws.filtered_signal,
    );

    ws.zero_crossings
        .compute(&mut ws.filtered_signal, y_length, fs);

    if !ws.zero_crossings.has_enough_events() {
        f0_candidate.fill(0.0);
        return;
    }

    ws.zero_crossings
        .interpolate(temporal_positions, &mut ws.interpolated, &mut ws.index);
    let set = &ws.interpolated;
    let upper = boundary_f0 * 1.1;
    let lower = boundary_f0 * 0.9;
    for i in 0..temporal_positions.len() {
        let c = (set[0][i] + set[1][i] + set[2][i] + set[3][i]) / 4.0;
        f0_candidate[i] = if c > upper || c < lower || c > f0_ceil || c < f0_floor {
            0.0
        } else {
            c
        };
    }
}

/// `f0_candidates[t]` is the candidate row of frame t, `max_candidates` wide.
fn detect_official_f0_candidates(
    raw_f0_candidates: &[Vec<f64>],
    f0_candidates: &mut [Vec<f64>],
) -> usize {
    let number_of_channels = raw_f0_candidates.len();
    let mut number_of_candidates = 0;
    let mut vuv = vec![0i32; number_of_channels];
    let mut st = vec![0usize; number_of_channels];
    let mut ed = vec![0usize; number_of_channels];
    for (i, f0_list) in f0_candidates.iter_mut().enumerate() {
        for j in 0..number_of_channels {
            vuv[j] = (raw_f0_candidates[j][i] > 0.0) as i32;
        }
        vuv[0] = 0;
        vuv[number_of_channels - 1] = 0;

        let mut number_of_voiced_sections = 0;
        for j in 1..number_of_channels {
            let tmp = vuv[j] - vuv[j - 1];
            if tmp == 1 {
                st[number_of_voiced_sections] = j;
            }
            if tmp == -1 {
                ed[number_of_voiced_sections] = j;
                number_of_voiced_sections += 1;
            }
        }

        let mut count = 0;
        for k in 0..number_of_voiced_sections {
            if (ed[k] as i64 - st[k] as i64) < 10 {
                continue;
            }
            let mut tmp_f0 = 0.0;
            for raw in &raw_f0_candidates[st[k]..ed[k]] {
                tmp_f0 += raw[i];
            }
            tmp_f0 /= (ed[k] - st[k]) as f64;
            f0_list[count] = tmp_f0;
            count += 1;
        }
        for v in &mut f0_list[count..] {
            *v = 0.0;
        }
        number_of_candidates = number_of_candidates.max(count);
    }
    number_of_candidates
}

fn overlap_f0_candidates(number_of_candidates: usize, f0_candidates: &mut [Vec<f64>]) {
    let f0_length = f0_candidates.len();
    let n = 3;
    for i in 1..=n {
        for j in 0..number_of_candidates {
            for k in i..f0_length {
                f0_candidates[k][j + number_of_candidates * i] = f0_candidates[k - i][j];
            }
            for k in 0..f0_length.saturating_sub(i) {
                f0_candidates[k][j + number_of_candidates * (i + n)] = f0_candidates[k + i][j];
            }
        }
    }
}

/// `FixF0` and `GetRefinedF0`: the refined f0 and its score, both 0 when rejected.
fn get_refined_f0(
    x: &[f64],
    fs: f64,
    current_position: f64,
    current_f0: f64,
    f0_floor: f64,
    f0_ceil: f64,
    ifreq: &mut InstantaneousFrequency,
) -> (f64, f64) {
    if current_f0 <= 0.0 {
        return (0.0, 0.0);
    }

    let half_window_length = (1.5 * fs / current_f0 + 1.0) as i32;
    let window_length_in_time = (2.0 * half_window_length as f64 + 1.0) / fs;
    let base_time_length = (half_window_length * 2 + 1) as usize;
    let fft_size = 2.0f64
        .powf(2.0 + ((half_window_length as f64 * 2.0 + 1.0).ln() / LOG2) as i32 as f64)
        as usize;

    let base_time0 = (-half_window_length) as f64 / fs;
    let basic_index = matlab_round((current_position + base_time0) * fs + 0.001);
    ifreq.base_index.clear();
    ifreq
        .base_index
        .extend((0..base_time_length as i32).map(|i| basic_index + i));
    ifreq.analyze(x, fs, current_position, window_length_in_time, fft_size);

    let number_of_harmonics = ((fs / 2.0 / current_f0) as i32).min(6).max(0) as usize;
    let power_spectrum = &ifreq.power_spectrum;
    let numerator_i = &ifreq.numerator_i;
    let mut denominator = 0.0;
    let mut numerator = 0.0;
    let mut score = 0.0;
    for i in 0..number_of_harmonics {
        let index = matlab_round(current_f0 * fft_size as f64 / fs * (i + 1) as f64) as usize;
        let instantaneous_frequency = if power_spectrum[index] == 0.0 {
            0.0
        } else {
            index as f64 * fs / fft_size as f64
                + numerator_i[index] / power_spectrum[index] * fs / 2.0 / PI
        };
        let amplitude = power_spectrum[index].sqrt();
        numerator += amplitude * instantaneous_frequency;
        denominator += amplitude * (i as f64 + 1.0);
        score += ((instantaneous_frequency / (i as f64 + 1.0) - current_f0) / current_f0).abs();
    }
    let refined_f0 = numerator / (denominator + MY_SAFE_GUARD_MINIMUM);
    let score = 1.0 / (score / number_of_harmonics as f64 + MY_SAFE_GUARD_MINIMUM);

    if refined_f0 < f0_floor || refined_f0 > f0_ceil || score < 2.5 {
        return (0.0, 0.0);
    }
    (refined_f0, score)
}

fn select_best_f0(reference_f0: f64, f0_candidates: &[f64], allowed_range: f64) -> (f64, f64) {
    let mut best_f0 = 0.0;
    let mut best_error = allowed_range;
    for &candidate in f0_candidates {
        let tmp = (reference_f0 - candidate).abs() / reference_f0;
        if tmp > best_error {
            continue;
        }
        best_f0 = candidate;
        best_error = tmp;
    }
    (best_f0, best_error)
}

fn remove_unreliable_candidates(
    number_of_candidates: usize,
    f0_candidates: &mut [Vec<f64>],
    f0_scores: &mut [Vec<f64>],
) {
    let f0_length = f0_candidates.len();
    let tmp_f0_candidates: Vec<Vec<f64>> = f0_candidates
        .iter()
        .map(|row| row[..number_of_candidates].to_vec())
        .collect();
    let threshold = 0.05;
    for i in 1..f0_length.saturating_sub(1) {
        for j in 0..number_of_candidates {
            let reference_f0 = f0_candidates[i][j];
            if reference_f0 == 0.0 {
                continue;
            }
            let (_, error1) = select_best_f0(reference_f0, &tmp_f0_candidates[i + 1], 1.0);
            let (_, error2) = select_best_f0(reference_f0, &tmp_f0_candidates[i - 1], 1.0);
            let min_error = if error1 < error2 { error1 } else { error2 };
            if min_error <= threshold {
                continue;
            }
            f0_candidates[i][j] = 0.0;
            f0_scores[i][j] = 0.0;
        }
    }
}

fn get_boundary_list(f0: &[f64], boundary_list: &mut Vec<usize>) {
    let f0_length = f0.len();
    boundary_list.clear();
    let vuv = |i: usize| {
        if i == 0 || i == f0_length - 1 {
            0
        } else {
            (f0[i] > 0.0) as i32
        }
    };
    for i in 1..f0_length {
        if vuv(i) - vuv(i - 1) != 0 {
            let number_of_boundaries = boundary_list.len();
            boundary_list.push(i - number_of_boundaries % 2);
        }
    }
}

fn fix_step1(f0_base: &[f64], allowed_range: f64, f0_step1: &mut [f64]) {
    f0_step1.fill(0.0);
    for i in 2..f0_base.len() {
        if f0_base[i] == 0.0 {
            continue;
        }
        let reference_f0 = f0_base[i - 1] * 2.0 - f0_base[i - 2];
        let is_jump = ((f0_base[i] - reference_f0) / reference_f0).abs() > allowed_range
            && (f0_base[i] - f0_base[i - 1]).abs() / f0_base[i - 1] > allowed_range;
        f0_step1[i] = if is_jump { 0.0 } else { f0_base[i] };
    }
}

fn fix_step2(f0_step1: &[f64], voice_range_minimum: usize, f0_step2: &mut [f64]) {
    f0_step2.copy_from_slice(f0_step1);
    let mut boundary_list = Vec::new();
    get_boundary_list(f0_step1, &mut boundary_list);
    for i in 0..boundary_list.len() / 2 {
        if boundary_list[i * 2 + 1] - boundary_list[i * 2] >= voice_range_minimum {
            continue;
        }
        for v in &mut f0_step2[boundary_list[i * 2]..=boundary_list[i * 2 + 1]] {
            *v = 0.0;
        }
    }
}

fn get_multi_channel_f0(f0: &[f64], boundary_list: &[usize]) -> Vec<Vec<f64>> {
    let f0_length = f0.len();
    (0..boundary_list.len() / 2)
        .map(|i| {
            let mut channel = vec![0.0; f0_length];
            let (st, ed) = (boundary_list[i * 2], boundary_list[i * 2 + 1]);
            channel[st..=ed].copy_from_slice(&f0[st..=ed]);
            channel
        })
        .collect()
}

fn extend_f0(
    origin: usize,
    last_point: usize,
    shift: isize,
    f0_candidates: &[Vec<f64>],
    number_of_candidates: usize,
    allowed_range: f64,
    extended_f0: &mut [f64],
) -> usize {
    let threshold = 4;
    let mut tmp_f0 = extended_f0[origin];
    let mut shifted_origin = origin;
    let distance = (last_point as isize - origin as isize).unsigned_abs();
    let mut count = 0;
    for i in 0..=distance {
        let target = (origin as isize + shift * i as isize + shift) as usize;
        let (best, _) = select_best_f0(
            tmp_f0,
            &f0_candidates[target][..number_of_candidates],
            allowed_range,
        );
        extended_f0[target] = best;
        if best == 0.0 {
            count += 1;
        } else {
            tmp_f0 = best;
            count = 0;
            shifted_origin = target;
        }
        if count == threshold {
            break;
        }
    }
    shifted_origin
}

/// `Extend` and `ExtendSub`: extends each channel in place, then moves the channels that are
/// long enough to the front. Returns how many there are.
fn extend(
    multi_channel_f0: &mut [Vec<f64>],
    f0_length: usize,
    boundary_list: &mut [usize],
    f0_candidates: &[Vec<f64>],
    number_of_candidates: usize,
    allowed_range: f64,
) -> usize {
    let threshold = 100;
    let number_of_sections = multi_channel_f0.len();
    for i in 0..number_of_sections {
        let ed = boundary_list[i * 2 + 1];
        boundary_list[i * 2 + 1] = extend_f0(
            ed,
            (f0_length - 2).min(ed + threshold),
            1,
            f0_candidates,
            number_of_candidates,
            allowed_range,
            &mut multi_channel_f0[i],
        );
        let st = boundary_list[i * 2];
        boundary_list[i * 2] = extend_f0(
            st,
            (st as isize - threshold as isize).max(1) as usize,
            -1,
            f0_candidates,
            number_of_candidates,
            allowed_range,
            &mut multi_channel_f0[i],
        );
    }

    let threshold = 2200.0;
    let mut count = 0;
    // The mean is not reset between sections, as in WORLD.
    let mut mean_f0 = 0.0;
    for i in 0..number_of_sections {
        let st = boundary_list[i * 2];
        let ed = boundary_list[i * 2 + 1];
        for j in st..ed {
            mean_f0 += multi_channel_f0[i][j];
        }
        mean_f0 /= (ed as f64) - (st as f64);
        if threshold / mean_f0 < (ed as f64) - (st as f64) {
            multi_channel_f0.swap(count, i);
            boundary_list.swap(count * 2, i * 2);
            boundary_list.swap(count * 2 + 1, i * 2 + 1);
            count += 1;
        }
    }
    count
}

fn search_score(f0: f64, f0_candidates: &[f64], f0_scores: &[f64]) -> f64 {
    let mut score = 0.0;
    for (candidate, &candidate_score) in f0_candidates.iter().zip(f0_scores) {
        if f0 == *candidate && score < candidate_score {
            score = candidate_score;
        }
    }
    score
}

fn merge_f0(
    multi_channel_f0: &[Vec<f64>],
    boundary_list: &mut [usize],
    number_of_channels: usize,
    f0_candidates: &[Vec<f64>],
    f0_scores: &[Vec<f64>],
    number_of_candidates: usize,
    merged_f0: &mut [f64],
) {
    let mut order: Vec<usize> = (0..number_of_channels).collect();
    for i in 1..number_of_channels {
        for j in (0..i).rev() {
            if boundary_list[order[j] * 2] > boundary_list[order[i] * 2] {
                order.swap(i, j);
            } else {
                break;
            }
        }
    }

    merged_f0.copy_from_slice(&multi_channel_f0[0]);
    for i in 1..number_of_channels {
        let channel = &multi_channel_f0[order[i]];
        let st2 = boundary_list[order[i] * 2];
        let ed2 = boundary_list[order[i] * 2 + 1];
        if st2 as isize - boundary_list[1] as isize > 0 {
            merged_f0[st2..=ed2].copy_from_slice(&channel[st2..=ed2]);
            boundary_list[0] = st2;
            boundary_list[1] = ed2;
            continue;
        }
        let st1 = boundary_list[0];
        let ed1 = boundary_list[1];
        if st1 <= st2 && ed1 >= ed2 {
            boundary_list[1] = ed1;
            continue;
        }
        let mut score1 = 0.0;
        let mut score2 = 0.0;
        for k in st2..=ed1 {
            let candidates = &f0_candidates[k][..number_of_candidates];
            let scores = &f0_scores[k][..number_of_candidates];
            score1 += search_score(merged_f0[k], candidates, scores);
            score2 += search_score(channel[k], candidates, scores);
        }
        let from = if score1 > score2 { ed1 } else { st2 };
        for k in from..=ed2 {
            merged_f0[k] = channel[k];
        }
        boundary_list[1] = ed2;
    }
}

fn fix_step3(
    f0_step2: &[f64],
    number_of_candidates: usize,
    f0_candidates: &[Vec<f64>],
    allowed_range: f64,
    f0_scores: &[Vec<f64>],
    f0_step3: &mut [f64],
) {
    let f0_length = f0_step2.len();
    f0_step3.copy_from_slice(f0_step2);
    let mut boundary_list = Vec::new();
    get_boundary_list(f0_step2, &mut boundary_list);
    let mut multi_channel_f0 = get_multi_channel_f0(f0_step2, &boundary_list);
    let number_of_channels = extend(
        &mut multi_channel_f0,
        f0_length,
        &mut boundary_list,
        f0_candidates,
        number_of_candidates,
        allowed_range,
    );
    if number_of_channels != 0 {
        merge_f0(
            &multi_channel_f0,
            &mut boundary_list,
            number_of_channels,
            f0_candidates,
            f0_scores,
            number_of_candidates,
            f0_step3,
        );
    }
}

fn fix_step4(f0_step3: &[f64], threshold: usize, f0_step4: &mut [f64]) {
    f0_step4.copy_from_slice(f0_step3);
    let mut boundary_list = Vec::new();
    get_boundary_list(f0_step3, &mut boundary_list);
    let number_of_voiced_sections = boundary_list.len() / 2;
    for i in 0..number_of_voiced_sections.saturating_sub(1) {
        let distance = boundary_list[(i + 1) * 2] as isize - boundary_list[i * 2 + 1] as isize - 1;
        if distance >= threshold as isize {
            continue;
        }
        let tmp0 = f0_step3[boundary_list[i * 2 + 1]] + 1.0;
        let tmp1 = f0_step3[boundary_list[(i + 1) * 2]] - 1.0;
        let coefficient = (tmp1 - tmp0) / (distance as f64 + 1.0);
        let mut count = 1;
        for j in boundary_list[i * 2 + 1] + 1..boundary_list[(i + 1) * 2] {
            f0_step4[j] = tmp0 + coefficient * count as f64;
            count += 1;
        }
    }
}

fn fix_f0_contour(
    f0_candidates: &[Vec<f64>],
    f0_scores: &[Vec<f64>],
    number_of_candidates: usize,
    best_f0_contour: &mut [f64],
) {
    let f0_length = f0_candidates.len();
    let mut tmp_f0_contour1 = vec![0.0; f0_length];
    let mut tmp_f0_contour2 = vec![0.0; f0_length];

    for i in 0..f0_length {
        let mut tmp_best_score = 0.0;
        tmp_f0_contour1[i] = 0.0;
        for j in 0..number_of_candidates {
            if f0_scores[i][j] > tmp_best_score {
                tmp_f0_contour1[i] = f0_candidates[i][j];
                tmp_best_score = f0_scores[i][j];
            }
        }
    }
    fix_step1(&tmp_f0_contour1, 0.008, &mut tmp_f0_contour2);
    fix_step2(&tmp_f0_contour2, 6, &mut tmp_f0_contour1);
    fix_step3(
        &tmp_f0_contour1,
        number_of_candidates,
        f0_candidates,
        0.18,
        f0_scores,
        &mut tmp_f0_contour2,
    );
    fix_step4(&tmp_f0_contour2, 9, best_f0_contour);
}

fn filtering_f0(a: &[f64; 2], b: &[f64; 2], x: &mut [f64], st: usize, ed: usize, y: &mut [f64]) {
    let x_length = x.len();
    let mut tmp_x = vec![0.0; x_length];
    let first = x[st];
    let last = x[ed];
    x[..st].fill(first);
    x[ed + 1..].fill(last);

    let mut w = [0.0f64; 2];
    for i in 0..x_length {
        let wt = x[i] + a[0] * w[0] + a[1] * w[1];
        tmp_x[x_length - i - 1] = b[0] * wt + b[1] * w[0] + b[0] * w[1];
        w[1] = w[0];
        w[0] = wt;
    }

    w = [0.0, 0.0];
    for i in 0..x_length {
        let wt = tmp_x[i] + a[0] * w[0] + a[1] * w[1];
        y[x_length - i - 1] = b[0] * wt + b[1] * w[0] + b[0] * w[1];
        w[1] = w[0];
        w[0] = wt;
    }
}

fn smooth_f0_contour(f0: &[f64], smoothed_f0: &mut [f64]) {
    let b = [0.0078202080334971724, 0.015640416066994345];
    let a = [1.7347257688092754, -0.76600660094326412];
    let lag = 300;
    let f0_length = f0.len();
    let new_f0_length = f0_length + lag * 2;
    let mut f0_contour = vec![0.0; new_f0_length];
    f0_contour[lag..lag + f0_length].copy_from_slice(f0);

    let mut boundary_list = Vec::new();
    get_boundary_list(&f0_contour, &mut boundary_list);
    let mut multi_channel_f0 = get_multi_channel_f0(&f0_contour, &boundary_list);

    for i in 0..boundary_list.len() / 2 {
        let (st, ed) = (boundary_list[i * 2], boundary_list[i * 2 + 1]);
        filtering_f0(&a, &b, &mut multi_channel_f0[i], st, ed, &mut f0_contour);
        for j in st..=ed {
            smoothed_f0[j - lag] = f0_contour[j];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn harvest_general_body(
    x: &[f64],
    fs: i32,
    frame_period: i32,
    f0_floor: f64,
    f0_ceil: f64,
    channels_in_octave: f64,
    speed: i32,
    temporal_positions: &mut [f64],
    f0: &mut [f64],
) {
    let x_length = x.len();
    let adjusted_f0_floor = f0_floor * 0.9;
    let adjusted_f0_ceil = f0_ceil * 1.1;
    let number_of_channels =
        1 + ((adjusted_f0_ceil / adjusted_f0_floor).ln() / LOG2 * channels_in_octave) as usize;
    let boundary_f0_list: Vec<f64> = (0..number_of_channels)
        .map(|i| adjusted_f0_floor * 2.0f64.powf((i + 1) as f64 / channels_in_octave))
        .collect();

    let decimation_ratio = speed.min(12).max(1);
    let y_length = (x_length as f64 / decimation_ratio as f64).ceil() as usize;
    let actual_fs = fs as f64 / decimation_ratio as f64;
    let fft_size = get_suitable_fft_size(
        y_length as i32 + 5 + 2 * (2.0 * actual_fs / boundary_f0_list[0]) as i32,
    );

    let mut plan = RealFft::new(fft_size);
    let (y, y_spectrum) =
        get_waveform_and_spectrum(x, y_length, fft_size, decimation_ratio, &mut plan);

    let f0_length = get_samples_for_harvest(fs, x_length, frame_period as f64);
    for i in 0..f0_length {
        temporal_positions[i] = (i as i32 * frame_period) as f64 / 1000.0;
        f0[i] = 0.0;
    }

    let overlap_parameter = 7;
    let max_candidates =
        matlab_round(number_of_channels as f64 / 10.0) as usize * overlap_parameter;
    let mut f0_candidates = vec![vec![0.0; max_candidates]; f0_length];
    let mut f0_candidates_score = vec![vec![0.0; max_candidates]; f0_length];

    let mut ws = BandWorkspace {
        plan,
        filter: vec![0.0; fft_size],
        filter_spectrum: vec![[0.0; 2]; fft_size],
        filtered_signal: vec![0.0; fft_size],
        zero_crossings: ZeroCrossings::new(y_length),
        interpolated: std::array::from_fn(|_| vec![0.0; f0_length]),
        index: Vec::new(),
    };
    let mut raw_f0_candidates = vec![vec![0.0; f0_length]; number_of_channels];
    for (i, raw) in raw_f0_candidates.iter_mut().enumerate() {
        get_f0_candidate_from_raw_event(
            boundary_f0_list[i],
            actual_fs,
            &y_spectrum,
            y_length,
            f0_floor,
            f0_ceil,
            &temporal_positions[..f0_length],
            &mut ws,
            raw,
        );
    }
    drop(ws);

    let number_of_candidates =
        detect_official_f0_candidates(&raw_f0_candidates, &mut f0_candidates);
    drop(raw_f0_candidates);
    overlap_f0_candidates(number_of_candidates, &mut f0_candidates);
    let number_of_candidates = number_of_candidates * overlap_parameter;

    let mut ifreq = InstantaneousFrequency::default();
    let y = &y[..y_length];
    for i in 0..f0_length {
        for j in 0..number_of_candidates {
            let (refined, score) = get_refined_f0(
                y,
                actual_fs,
                temporal_positions[i],
                f0_candidates[i][j],
                f0_floor,
                f0_ceil,
                &mut ifreq,
            );
            f0_candidates[i][j] = refined;
            f0_candidates_score[i][j] = score;
        }
    }
    remove_unreliable_candidates(
        number_of_candidates,
        &mut f0_candidates,
        &mut f0_candidates_score,
    );

    let mut best_f0_contour = vec![0.0; f0_length];
    fix_f0_contour(
        &f0_candidates,
        &f0_candidates_score,
        number_of_candidates,
        &mut best_f0_contour,
    );
    smooth_f0_contour(&best_f0_contour, &mut f0[..f0_length]);
}

/// Writes `get_samples_for_harvest` frames into `temporal_positions` and `f0`.
pub fn harvest(
    x: &[f64],
    fs: i32,
    option: &HarvestOption,
    temporal_positions: &mut [f64],
    f0: &mut [f64],
) {
    let target_fs = 8000.0;
    let dimension_ratio = matlab_round(fs as f64 / target_fs);
    let channels_in_octave = 40.0;

    if option.frame_period == 1.0 {
        harvest_general_body(
            x,
            fs,
            1,
            option.f0_floor,
            option.f0_ceil,
            channels_in_octave,
            dimension_ratio,
            temporal_positions,
            f0,
        );
        return;
    }

    let basic_frame_period = 1;
    let basic_f0_length = get_samples_for_harvest(fs, x.len(), basic_frame_period as f64);
    let mut basic_f0 = vec![0.0; basic_f0_length];
    let mut basic_temporal_positions = vec![0.0; basic_f0_length];
    harvest_general_body(
        x,
        fs,
        basic_frame_period,
        option.f0_floor,
        option.f0_ceil,
        channels_in_octave,
        dimension_ratio,
        &mut basic_temporal_positions,
        &mut basic_f0,
    );

    let f0_length = get_samples_for_harvest(fs, x.len(), option.frame_period);
    for i in 0..f0_length {
        temporal_positions[i] = i as f64 * option.frame_period / 1000.0;
        let index = matlab_round(temporal_positions[i] * 1000.0).min(basic_f0_length as i32 - 1);
        f0[i] = basic_f0[index as usize];
    }
}
