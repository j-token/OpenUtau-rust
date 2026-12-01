//! Splits audio at its silences (C# `Analysis/AudioSlicer.cs`, after openvpi/audio-slicer's
//! slicer2.py), so transcription models see phrase-length chunks.

pub const SAMPLE_RATE: u32 = 44100;
const THRESHOLD: f64 = 0.02;
const HOP_SIZE: usize = 441;
const WIN_SIZE: usize = 1764;
const MIN_LENGTH: usize = 100;
const MIN_INTERVAL: usize = 20;
const MAX_SIL_KEPT: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    /// Where the chunk starts in the sliced audio.
    pub offset_ms: f64,
    pub samples: Vec<f32>,
}

impl Chunk {
    fn of(samples: &[f32], start: usize, end: usize) -> Self {
        Self { offset_ms: start as f64 * (1000.0 / SAMPLE_RATE as f64), samples: samples[start..end].to_vec() }
    }
}

/// librosa-style RMS over centered, zero-padded frames.
fn rms(samples: &[f32], frame_length: usize, hop_length: usize) -> Vec<f64> {
    let mut squared = vec![0.0f32; samples.len() + frame_length];
    for (i, &v) in samples.iter().enumerate() {
        squared[frame_length / 2 + i] = v * v;
    }
    (0..samples.len() / hop_length)
        .map(|i| {
            let frame = &squared[i * hop_length..i * hop_length + frame_length];
            (frame.iter().map(|&v| v as f64).sum::<f64>() / frame_length as f64).sqrt()
        })
        .collect()
}

/// numpy's argmin: the first minimum.
fn argmin(values: &[f64]) -> usize {
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    values.iter().position(|&v| v == min).unwrap_or(0)
}

pub fn slice(samples: &[f32]) -> Vec<Chunk> {
    let whole = || vec![Chunk { offset_ms: 0.0, samples: samples.to_vec() }];
    if samples.len().div_ceil(HOP_SIZE) <= MIN_LENGTH {
        return whole();
    }
    let rms_list = rms(samples, WIN_SIZE, HOP_SIZE);
    let mut sil_tags: Vec<(usize, usize)> = Vec::new();
    let mut silence_start: Option<usize> = None;
    let mut clip_start = 0;
    for (i, &frame_rms) in rms_list.iter().enumerate() {
        if frame_rms < THRESHOLD {
            silence_start.get_or_insert(i);
            continue;
        }
        let Some(start) = silence_start else {
            continue;
        };
        let is_leading_silence = start == 0 && i > MAX_SIL_KEPT;
        let need_slice_middle = i - start >= MIN_INTERVAL && i - clip_start >= MIN_LENGTH;
        if !is_leading_silence && !need_slice_middle {
            silence_start = None;
            continue;
        }

        let left_min = || argmin(&rms_list[start..=start + MAX_SIL_KEPT]) + start;
        let right_min = || argmin(&rms_list[i - MAX_SIL_KEPT..=i]) + i - MAX_SIL_KEPT;
        if i - start <= MAX_SIL_KEPT {
            let pos = argmin(&rms_list[start..=i]) + start;
            sil_tags.push(if start == 0 { (0, pos) } else { (pos, pos) });
            clip_start = pos;
        } else if i - start <= MAX_SIL_KEPT * 2 {
            let pos = argmin(&rms_list[i - MAX_SIL_KEPT..=start + MAX_SIL_KEPT]) + i - MAX_SIL_KEPT;
            let (pos_l, pos_r) = (left_min(), right_min());
            if start == 0 {
                sil_tags.push((0, pos_r));
                clip_start = pos_r;
            } else {
                sil_tags.push((pos_l.min(pos), pos_r.max(pos)));
                clip_start = pos_r.max(pos);
            }
        } else {
            let (pos_l, pos_r) = (left_min(), right_min());
            sil_tags.push(if start == 0 { (0, pos_r) } else { (pos_l, pos_r) });
            clip_start = pos_r;
        }
        silence_start = None;
    }

    let total_frames = rms_list.len();
    if let Some(start) = silence_start.filter(|&s| total_frames - s >= MIN_INTERVAL) {
        let silence_end = total_frames.min(start + MAX_SIL_KEPT);
        let pos = argmin(&rms_list[start..=silence_end]) + start;
        sil_tags.push((pos, total_frames + 1));
    }

    let (Some(&first), Some(&last)) = (sil_tags.first(), sil_tags.last()) else {
        return whole();
    };
    let mut chunks = Vec::new();
    if first.0 > 0 {
        chunks.push(Chunk::of(samples, 0, first.0 * HOP_SIZE));
    }
    for pair in sil_tags.windows(2) {
        chunks.push(Chunk::of(samples, pair[0].1 * HOP_SIZE, pair[1].0 * HOP_SIZE));
    }
    if last.1 < total_frames {
        chunks.push(Chunk::of(samples, last.1 * HOP_SIZE, total_frames * HOP_SIZE));
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f64) -> Vec<f32> {
        (0..(seconds * SAMPLE_RATE as f64) as usize).map(|i| (i as f64 * 0.05).sin() as f32 * 0.5).collect()
    }

    fn silence(seconds: f64) -> Vec<f32> {
        vec![0.0; (seconds * SAMPLE_RATE as f64) as usize]
    }

    #[test]
    fn short_audio_is_one_chunk() {
        let samples = tone(0.5);

        let chunks = slice(&samples);

        assert_eq!(chunks, vec![Chunk { offset_ms: 0.0, samples }]);
    }

    #[test]
    fn a_long_pause_between_phrases_splits_them() {
        let samples = [tone(2.0), silence(1.0), tone(2.0)].concat();

        let chunks = slice(&samples);

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].offset_ms, 0.0);
        assert!(chunks[0].samples.len() > 88200 && chunks[0].samples.len() < 88200 + 44100);
        assert!(chunks[1].offset_ms > 2000.0 && chunks[1].offset_ms < 3000.0);
    }

    #[test]
    fn leading_silence_is_dropped() {
        let samples = [silence(1.0), tone(3.0)].concat();

        let chunks = slice(&samples);

        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].offset_ms >= 800.0 && chunks[0].offset_ms <= 1000.0);
    }
}
