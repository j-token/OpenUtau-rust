//! worldline_test.cpp, model/continuous_noise_test.cpp and model/effects_test.cpp, plus the
//! expectations OpenUtau.Test places on these exports (WorldlineR11Test, HifiPostProcessTest).

use openutau_worldline::continuous_noise::{
    continuous_noise, smooth_freq, window_power, Mt19937_64,
};
use openutau_worldline::effects::{shift_gender, shift_gender_frames};
use openutau_worldline::*;

fn level_db(y: &[f64], s: f64) -> f64 {
    let lo = y.len() / 10;
    let hi = y.len() * 9 / 10;
    let sum: f64 = y[lo..hi].iter().map(|v| v * v).sum();
    10.0 * (sum / (hi - lo) as f64 / s).log10()
}

#[test]
fn f0_of_nothing_is_empty() {
    let mut f0_out: [f64; 0] = [];

    assert_eq!(f0(&[], 44100, 10.0, F0Method::Dio, &mut f0_out), 0);
    assert_eq!(f0_frame_count(0, 44100, 10.0, F0Method::Dio), 0);
}

#[test]
fn f0_fills_the_buffer_sized_by_f0_frame_count() {
    let samples = vec![0.0f32; 44100];
    for method in [F0Method::Silence, F0Method::Dio, F0Method::Pyin] {
        let count = f0_frame_count(samples.len(), 44100, 10.0, method);
        assert!(count > 0);
        let mut f0_out = vec![-1.0; count];

        let written = f0(&samples, 44100, 10.0, method, &mut f0_out);

        assert!(
            written > 0 && written <= count,
            "{method:?}: {written} of {count}"
        );
        assert_ne!(*f0_out.last().unwrap(), -1.0, "{method:?}");
    }
}

#[test]
fn f0_method_codes_follow_the_c_api() {
    assert_eq!(F0Method::from_code(-1), F0Method::Silence);
    assert_eq!(F0Method::from_code(0), F0Method::Dio);
    assert_eq!(F0Method::from_code(1), F0Method::Harvest);
    assert_eq!(F0Method::from_code(2), F0Method::Pyin);
    assert_eq!(F0Method::from_code(7), F0Method::Dio);
}

/// Unvoiced, flat sp and fully aperiodic: the output is the noise half alone, at WORLD's
/// noise level (per-sample variance sp). Also WorldlineR11Test.ContinuousNoiseMatchesWorldNoiseLevel.
#[test]
fn continuous_noise_synthesis_is_at_world_noise_level() {
    let (fs, hop, fft_size) = (44100, 220, 2048);
    let sp_size = fft_size / 2 + 1;
    let frames = 400;
    let s = 1e-4;
    let f0 = vec![0.0; frames];
    let sp = vec![s; frames * sp_size];
    let harmonic_sp = vec![s; frames * sp_size];
    let ap = vec![1.0; frames * sp_size];
    let stretch = vec![1.0; frames];
    let half = vec![0.5; frames];
    let one = vec![1.0; frames];
    let frame_period = hop as f64 * 1000.0 / fs as f64;
    let length = world_synthesis_sample_count(frames, frame_period, fs);
    let mut y = vec![0.0; length];

    let written = world_synthesis_continuous_noise(
        &f0,
        &sp,
        &harmonic_sp,
        &ap,
        &stretch,
        fft_size,
        hop,
        fs,
        1,
        &mut y,
        &half,
        &half,
        &half,
        &one,
    );

    assert_eq!(written, length);
    let db = level_db(&y, s);
    assert!(db.abs() <= 0.5, "{db} dB");
}

/// WORLD's noise with a flat spectrum S has per-sample variance S: the shaped noise must
/// match that level whatever alpha is.
#[test]
fn continuous_noise_matches_world_noise_level_for_any_alpha() {
    let hop = 441;
    let fft_size = 2048;
    let bins = fft_size / 2 + 1;
    let num_frames = 400;
    let length = (num_frames - 1) * hop;
    let s = 1e-4;
    let target = vec![s * window_power(hop); num_frames * bins];
    for a in [1.0, 0.5, 0.0] {
        let alpha = vec![a; num_frames];

        let y = continuous_noise(&target, num_frames, hop, length, &alpha, 7, fft_size);

        assert_eq!(y.len(), length);
        let db = level_db(&y, s);
        assert!(db.abs() <= 0.5, "alpha={a}: {db} dB");
    }
}

#[test]
fn continuous_noise_with_the_same_seed_is_the_same() {
    let (hop, fft_size) = (220, 2048);
    let bins = fft_size / 2 + 1;
    let num_frames = 50;
    let length = (num_frames - 1) * hop;
    let target = vec![1.0; num_frames * bins];
    let alpha = vec![0.5; num_frames];

    let a = continuous_noise(&target, num_frames, hop, length, &alpha, 3, fft_size);
    let b = continuous_noise(&target, num_frames, hop, length, &alpha, 3, fft_size);
    let c = continuous_noise(&target, num_frames, hop, length, &alpha, 4, fft_size);

    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[test]
fn smooth_freq_averages_with_replicated_edges() {
    let mut p = vec![0.0, 3.0, 6.0, 9.0];

    smooth_freq(&mut p, 4, 3);

    assert_eq!(p, [1.0, 3.0, 6.0, 8.0]);
}

/// The C++ standard fixes this value: the 10000th output of a default-constructed
/// `std::mt19937_64` (seed 5489).
#[test]
fn mt19937_64_matches_the_standard() {
    let mut engine = Mt19937_64::new(5489);
    let mut value = 0;
    for _ in 0..10000 {
        value = engine.next_u64();
    }
    assert_eq!(value, 9981545732273789042);
}

#[test]
fn shift_gender_keeps_a_flat_spectrum_flat() {
    for value in [-100, -50, -15, -1, 1, 15, 50, 100] {
        let mut sp = vec![1.0; 1025];

        shift_gender(&mut sp, value);

        assert!(sp.iter().all(|&v| v == 1.0), "value={value}");
    }
}

#[test]
fn shift_gender_samples_the_input_at_the_scaled_bin() {
    let width = 1025;
    for value in [-100, -50, -15, 15, 50, 100] {
        let mut sp: Vec<f64> = (0..width).map(|i| i as f64).collect();

        shift_gender(&mut sp, value);

        let ratio = 2.0f64.powf(value as f64 * 0.01);
        for (i, &v) in sp.iter().enumerate() {
            let expected = (i as f64 * ratio).min(width as f64 - 1.0);
            assert!((v - expected).abs() <= 1e-9, "value={value} bin={i}");
        }
    }
}

#[test]
fn shift_gender_frames_matches_the_single_frame_version() {
    let mut a: Vec<f64> = (0..513).map(|i| 1.0 + (i % 7) as f64).collect();
    let mut frames = vec![a.clone(), a.clone()];

    shift_gender(&mut a, -15);
    shift_gender_frames(&mut frames, -15);

    assert_eq!(frames[0], a);
    assert_eq!(frames[1], a);
}

/// HifiPostProcessTest.AutoGainFallsBackToTheSourcePeakWhenUnvoiced: a quiet note cut from a
/// loud recording is leveled by its own peak when voiced and by the recording's when not.
#[test]
fn resampler_auto_gain_falls_back_to_the_source_peak_when_unvoiced() {
    let voiced = resampler_auto_gain(0.05, 0.8, 1.0, 86);
    let unvoiced = resampler_auto_gain(0.05, 0.8, 0.0, 86);

    let voiced_ratio = voiced / (0.5f64 / 0.05).powf(0.86);
    let unvoiced_ratio = unvoiced / (0.5f64 / 0.8).powf(0.86);
    assert!((0.9..=1.0).contains(&voiced_ratio), "{voiced_ratio}");
    assert!((1.0..=1.01).contains(&unvoiced_ratio), "{unvoiced_ratio}");
    assert_eq!(resampler_auto_gain(0.05, 0.8, 1.0, 0), 1.0);
}
