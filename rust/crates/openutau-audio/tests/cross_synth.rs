use openutau_audio::signal_chain::{stft_blend, Fft};

fn sine(len: usize, step: f32) -> Vec<f32> {
    (0..len).map(|i| (i as f32 * step).sin()).collect()
}

fn cosine(len: usize, step: f32) -> Vec<f32> {
    (0..len).map(|i| (i as f32 * step).cos()).collect()
}

#[test]
fn bypasses_at_ratio_extremes() {
    let a = sine(4096, 0.01);
    let b = cosine(4096, 0.01);

    assert_eq!(a, stft_blend(Some(&a), Some(&b), Some(&[0.0]), None, None));
    assert_eq!(b, stft_blend(Some(&a), Some(&b), Some(&[1.0]), None, None));
}

#[test]
fn produces_finite_intermediate_blend() {
    let a = sine(4096, 0.01);
    let b = cosine(4096, 0.02);

    let result = stft_blend(Some(&a), Some(&b), Some(&[0.5, 0.5, 0.5, 0.5, 0.5]), None, None);

    assert_eq!(a.len(), result.len());
    assert!(result.iter().all(|s| s.is_finite()));
}

#[test]
fn fft_round_trip_scales_by_size() {
    let fft = Fft::new(8);
    let input = [1.0f32, 2.0, 3.0, 4.0, 0.0, -1.0, -2.0, 0.5];
    let mut re = input;
    let mut im = [0f32; 8];

    fft.direct(&mut re, &mut im);
    assert!((re[0] - 7.5).abs() < 1e-5);
    fft.inverse(&mut re, &mut im);

    for (out, expected) in re.iter().zip(input) {
        assert!((out / 8.0 - expected).abs() < 1e-5);
    }
}
