use std::f32::consts::PI;

use super::Fft;

const SAMPLE_RATE: f64 = 44100.0;
const EPS: f32 = 1e-8;
const FFT_SIZE: usize = 2048;
const HOP_SIZE: usize = 512;
const HALF: usize = FFT_SIZE / 2 + 1;
const TRANSIENT_THRESHOLD: f32 = 4.0;
const BYPASS_RATIO: f32 = 0.005;
const SILENCE_GATE_FLOOR: f32 = 0.001;

/// STFT cross-synthesis of two voices: magnitudes blended per frame by `frame_ratios`
/// (0 = all `a`, 1 = all `b`) with `a`'s phase vocoder phases. Optional anchors map times in `a`
/// (ms) to times in `b`.
///
/// Inputs at least one hop shorter than the FFT size index past their end, as in C# (which
/// throws); callers pass phrase-length audio.
pub fn stft_blend(
    a: Option<&[f32]>,
    b: Option<&[f32]>,
    frame_ratios: Option<&[f32]>,
    anchor_a: Option<&[f64]>,
    anchor_b: Option<&[f64]>,
) -> Vec<f32> {
    let (a, b) = match (a, b) {
        (None, Some(b)) => return b.to_vec(),
        (Some(a), None) => return a.to_vec(),
        (None, None) => return Vec::new(),
        (Some(a), Some(b)) => (a, b),
    };
    let length = a.len().max(b.len());
    let mut a = a.to_vec();
    let mut b = b.to_vec();
    a.resize(length, 0.0);
    b.resize(length, 0.0);
    match frame_ratios {
        None => return a,
        Some(ratios) if ratios.iter().all(|&r| r < 0.01) => return a,
        Some(ratios) if ratios.iter().all(|&r| r > 0.99) => return b,
        _ => {}
    }
    let frame_ratios = frame_ratios.unwrap();

    let inv_n = 1.0f32 / FFT_SIZE as f32;
    let fft = Fft::new(FFT_SIZE);
    let win = make_hann(FFT_SIZE);
    let omega: Vec<f32> = (0..HALF).map(|k| 2.0 * PI * k as f32 / FFT_SIZE as f32).collect();

    let mut phs_acc_a = vec![0f32; HALF];
    let mut phs_acc_b = vec![0f32; HALF];
    let mut prev_phs_a = vec![0f32; HALF];
    let mut prev_phs_b = vec![0f32; HALF];
    let mut first_frame = true;
    let mut prev_energy_a = 0f32;
    let mut prev_energy_b = 0f32;

    let mut output = vec![0f32; length];
    let mut wsum = vec![0f32; length];
    let mut re_a = vec![0f32; FFT_SIZE];
    let mut im_a = vec![0f32; FFT_SIZE];
    let mut re_b = vec![0f32; FFT_SIZE];
    let mut im_b = vec![0f32; FFT_SIZE];

    let anchors = match (anchor_a, anchor_b) {
        (Some(xs), Some(ys)) if xs.len() >= 2 => Some((xs, ys)),
        _ => None,
    };
    // C# integer division truncates toward zero, so a short input still yields one frame.
    let total_frames = (length as i64 - FFT_SIZE as i64) / HOP_SIZE as i64 + 1;

    for f in 0..total_frames.max(0) as usize {
        let pos_a = f * HOP_SIZE;
        let pos_b = match anchors {
            Some((xs, ys)) => {
                let t_a_ms = pos_a as f64 * 1000.0 / SAMPLE_RATE;
                let t_b_ms = if t_a_ms <= xs[0] {
                    ys[0]
                } else if t_a_ms >= xs[xs.len() - 1] {
                    ys[ys.len() - 1]
                } else {
                    piecewise_lerp(xs, ys, t_a_ms)
                };
                let max_pos = (length as i64 - FFT_SIZE as i64) as f64;
                (t_b_ms * SAMPLE_RATE / 1000.0).min(max_pos).max(0.0) as usize
            }
            None => pos_a,
        };

        let ratio = if f < frame_ratios.len() { frame_ratios[f] } else { frame_ratios.last().copied().unwrap_or(0.0) };

        for i in 0..FFT_SIZE {
            re_a[i] = a[pos_a + i] * win[i];
            im_a[i] = 0.0;
        }
        fft.direct(&mut re_a, &mut im_a);
        for i in 0..FFT_SIZE {
            re_b[i] = b[pos_b + i] * win[i];
            im_b[i] = 0.0;
        }
        fft.direct(&mut re_b, &mut im_b);

        let mut energy_a = 0f32;
        let mut energy_b = 0f32;
        for k in 0..HALF {
            energy_a += re_a[k] * re_a[k] + im_a[k] * im_a[k];
            energy_b += re_b[k] * re_b[k] + im_b[k] * im_b[k];
        }
        let silence_to_signal_a = !first_frame && prev_energy_a <= EPS && energy_a > EPS;
        let transient_a = !first_frame && prev_energy_a > EPS && energy_a / prev_energy_a > TRANSIENT_THRESHOLD;
        let silence_to_signal_b = !first_frame && prev_energy_b <= EPS && energy_b > EPS;
        let transient_b = !first_frame && prev_energy_b > EPS && energy_b / prev_energy_b > TRANSIENT_THRESHOLD;
        let reset_a = first_frame || silence_to_signal_a || transient_a;
        let reset_b = first_frame || silence_to_signal_b || transient_b;
        prev_energy_a = energy_a;
        prev_energy_b = energy_b;
        let bypass = ratio < BYPASS_RATIO;

        for k in 0..HALF {
            let mag_a = (re_a[k] * re_a[k] + im_a[k] * im_a[k]).sqrt();
            let mag_b = (re_b[k] * re_b[k] + im_b[k] * im_b[k]).sqrt();
            let raw_phs_a = im_a[k].atan2(re_a[k]);
            let raw_phs_b = im_b[k].atan2(re_b[k]);
            let expected_advance = omega[k] * HOP_SIZE as f32;

            if reset_a {
                phs_acc_a[k] = raw_phs_a;
            } else {
                let dp_a = wrap_pi(raw_phs_a - prev_phs_a[k] - expected_advance);
                phs_acc_a[k] += expected_advance + dp_a;
            }
            if reset_b {
                phs_acc_b[k] = raw_phs_b;
            } else {
                let dp_b = wrap_pi(raw_phs_b - prev_phs_b[k] - expected_advance);
                phs_acc_b[k] += expected_advance + dp_b;
            }
            prev_phs_a[k] = raw_phs_a;
            prev_phs_b[k] = raw_phs_b;

            if bypass {
                continue;
            }
            let silence_gate_a = 1f32.min(mag_a / SILENCE_GATE_FLOOR);
            let lin_blend = mag_a * (1.0 - ratio) + mag_b * ratio;
            let geo_blend = ((mag_a + EPS).ln() * (1.0 - ratio) + (mag_b + EPS).ln() * ratio).exp();
            let min_mag = mag_a.min(mag_b);
            let silence_weight = 1f32.min(min_mag / 0.01);
            let mag_out = (lin_blend + silence_weight * (geo_blend - lin_blend)) * silence_gate_a;
            let phs_out = phs_acc_a[k];
            re_a[k] = mag_out * phs_out.cos();
            im_a[k] = if k == 0 || k == HALF - 1 { 0.0 } else { mag_out * phs_out.sin() };

            if k > 0 && k < FFT_SIZE - k {
                re_a[FFT_SIZE - k] = re_a[k];
                im_a[FFT_SIZE - k] = -im_a[k];
            }
        }

        first_frame = false;
        if bypass {
            for i in 0..FFT_SIZE {
                let w = win[i];
                output[pos_a + i] += a[pos_a + i] * w * w;
                wsum[pos_a + i] += w * w;
            }
        } else {
            fft.inverse(&mut re_a, &mut im_a);
            for i in 0..FFT_SIZE {
                let w = win[i];
                output[pos_a + i] += re_a[i] * inv_n * w * w;
                wsum[pos_a + i] += w * w;
            }
        }
    }
    for (out, &w) in output.iter_mut().zip(wsum.iter()) {
        *out = if w > EPS { *out / w } else { 0.0 };
    }
    output
}

fn wrap_pi(x: f32) -> f32 {
    let mut x = (x + PI) % (2.0 * PI);
    if x < 0.0 {
        x += 2.0 * PI;
    }
    x - PI
}

fn make_hann(size: usize) -> Vec<f32> {
    (0..size).map(|i| (0.5 * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / size as f64).cos())) as f32).collect()
}

fn piecewise_lerp(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    for i in 0..xs.len() - 1 {
        let (lo, hi) = (xs[i], xs[i + 1]);
        if x >= lo && x <= hi {
            let span = hi - lo;
            if span < 1e-9 {
                return ys[i];
            }
            return ys[i] + (x - lo) / span * (ys[i + 1] - ys[i]);
        }
    }
    ys[ys.len() - 1]
}
