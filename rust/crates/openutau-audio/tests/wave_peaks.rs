use std::sync::Arc;

use openutau_core::format::wave_peaks::{WavePeaks, BLOCK_SIZE};

#[test]
fn min_max_matches_scan() {
    // Stereo with a partial last block, so ranges cover partial head and tail blocks, whole
    // blocks, and ranges inside one block.
    let channels = 2;
    let frames = BLOCK_SIZE * 5 + 37;
    let mut state = 1u64;
    let samples: Vec<f32> = (0..frames * channels)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32
        })
        .collect();
    let peaks = WavePeaks::new(Arc::new(samples.clone()), channels, 44100);
    assert_eq!(frames, peaks.frames);

    let points = [0, 1, 100, 255, 256, 257, 511, 512, 700, 1024, 1279, 1280, frames - 1, frames];
    for &from in &points {
        for &to in &points {
            if to <= from {
                continue;
            }
            for c in 0..channels {
                let mut min = f32::MAX;
                let mut max = f32::MIN;
                for f in from..to {
                    min = min.min(samples[f * channels + c]);
                    max = max.max(samples[f * channels + c]);
                }
                assert_eq!((min, max), peaks.min_max(c, from, to));
            }
        }
    }
}
