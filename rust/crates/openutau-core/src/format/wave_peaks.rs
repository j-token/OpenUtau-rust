use std::sync::Arc;

pub const BLOCK_SIZE: usize = 256;

/// Interleaved samples with per-block min/max of each channel, so the range of a
/// long span reads blocks instead of every sample.
#[derive(Debug)]
pub struct WavePeaks {
    pub sample_rate: i32,
    pub channels: usize,
    pub frames: usize,
    samples: Arc<Vec<f32>>,
    /// Indexed `[block * channels + channel]`.
    block_min: Vec<f32>,
    block_max: Vec<f32>,
}

impl WavePeaks {
    pub fn new(samples: Arc<Vec<f32>>, channels: usize, sample_rate: i32) -> Self {
        let channels = channels.max(1);
        let frames = samples.len() / channels;
        let blocks = frames / BLOCK_SIZE;
        let mut peaks = WavePeaks {
            sample_rate,
            channels,
            frames,
            samples,
            block_min: vec![0.0; blocks * channels],
            block_max: vec![0.0; blocks * channels],
        };
        for b in 0..blocks {
            for c in 0..channels {
                let (min, max) = peaks.scan(c, b * BLOCK_SIZE, (b + 1) * BLOCK_SIZE);
                peaks.block_min[b * channels + c] = min;
                peaks.block_max[b * channels + c] = max;
            }
        }
        peaks
    }

    /// Min and max of a channel over frames `[from, to)`, which must not be empty.
    pub fn min_max(&self, channel: usize, from: usize, to: usize) -> (f32, f32) {
        let first_block = from.div_ceil(BLOCK_SIZE);
        let end_block = to / BLOCK_SIZE;
        if first_block >= end_block {
            return self.scan(channel, from, to);
        }
        let (mut min, mut max) = (f32::MAX, f32::MIN);
        if from < first_block * BLOCK_SIZE {
            (min, max) = self.scan(channel, from, first_block * BLOCK_SIZE);
        }
        for b in first_block..end_block {
            min = min.min(self.block_min[b * self.channels + channel]);
            max = max.max(self.block_max[b * self.channels + channel]);
        }
        if end_block * BLOCK_SIZE < to {
            let (tail_min, tail_max) = self.scan(channel, end_block * BLOCK_SIZE, to);
            min = min.min(tail_min);
            max = max.max(tail_max);
        }
        (min, max)
    }

    fn scan(&self, channel: usize, from: usize, to: usize) -> (f32, f32) {
        let end = (to * self.channels).min(self.samples.len());
        self.samples[(from * self.channels + channel).min(end)..end]
            .iter()
            .step_by(self.channels)
            .fold((f32::MAX, f32::MIN), |(min, max), &v| (min.min(v), max.max(v)))
    }
}
