//! worldline/f0: the f0 estimators behind `F0`. Each returns `(f0, time_axis)`, one value per
//! frame, time in seconds.

use crate::pyin::{pyin_analyze, PyinConfig};
use crate::world::common::FLOOR_F0_STONE_MASK;
use crate::world::dio::{dio, get_samples_for_dio, DioOption};
use crate::world::harvest::{get_samples_for_harvest, harvest, HarvestOption};
use crate::world::stonemask::stonemask;

/// Dio refined by StoneMask.
pub fn estimate_dio(samples: &[f64], fs: i32, frame_ms: f64) -> (Vec<f64>, Vec<f64>) {
    let f0_len = get_samples_for_dio(fs, samples.len(), frame_ms);
    let mut f0 = vec![0.0; f0_len];
    let mut time_axis = vec![0.0; f0_len];
    let mut raw_f0 = vec![0.0; f0_len];
    let option = DioOption {
        frame_period: frame_ms,
        ..DioOption::default()
    };
    dio(samples, fs, &option, &mut time_axis, &mut raw_f0);
    stonemask(samples, fs, &time_axis, &raw_f0, &mut f0);
    (f0, time_axis)
}

fn average_voiced_f0(data: &[f64]) -> f64 {
    let mut voiced = 0;
    let mut sum = 0.0;
    for &v in data {
        if v > FLOOR_F0_STONE_MASK {
            voiced += 1;
            sum += v;
        }
    }
    if voiced == 0 {
        return 0.0;
    }
    sum / voiced as f64
}

/// Dio at a fifth of the frame period, each frame the mean of its five voiced sub-frames.
pub fn estimate_dio_ss(samples: &[f64], fs: i32, frame_ms: f64) -> (Vec<f64>, Vec<f64>) {
    const SUPERSAMPLING: usize = 5;
    let (mut f0, mut time_axis) = estimate_dio(samples, fs, frame_ms / SUPERSAMPLING as f64);
    let f0_len = get_samples_for_dio(fs, samples.len(), frame_ms);
    for i in 0..f0_len {
        let index = (i * SUPERSAMPLING).min(f0.len() - 1);
        let count = SUPERSAMPLING.min(f0.len() - index);
        f0[i] = average_voiced_f0(&f0[index..index + count]);
        time_axis[i] = time_axis[index];
    }
    f0.resize(f0_len, 0.0);
    time_axis.resize(f0_len, 0.0);
    (f0, time_axis)
}

pub fn estimate_harvest(samples: &[f64], fs: i32, frame_ms: f64) -> (Vec<f64>, Vec<f64>) {
    let f0_len = get_samples_for_harvest(fs, samples.len(), frame_ms);
    let mut f0 = vec![0.0; f0_len];
    let mut time_axis = vec![0.0; f0_len];
    let option = HarvestOption {
        frame_period: frame_ms,
        ..HarvestOption::default()
    };
    harvest(samples, fs, &option, &mut time_axis, &mut f0);
    (f0, time_axis)
}

/// pYIN with a hop of `round(fs * frame_ms / 1000)` samples. Its first frame is dropped, as
/// worldline does, so frame i is centered at hop * (i + 1) but reported at hop * i.
pub fn estimate_pyin(samples: &[f64], fs: i32, frame_ms: f64) -> (Vec<f64>, Vec<f64>) {
    let nhop = (fs as f64 * frame_ms / 1000.0).round() as usize;
    let raw_f0 = pyin_analyze(&PyinConfig::new(nhop), samples, fs as f64);
    let f0 = raw_f0.get(1..).unwrap_or_default().to_vec();
    let time_axis = (0..f0.len())
        .map(|i| 1.0 * nhop as f64 * i as f64 / fs as f64)
        .collect();
    (f0, time_axis)
}
