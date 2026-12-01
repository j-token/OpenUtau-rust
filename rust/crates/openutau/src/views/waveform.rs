//! The piano roll's `WaveformImage`: the rendered audio of the open part as a min/max
//! envelope (`WaveformEnvelope`), one column per pixel on a grid from the part's start.

use openutau_audio::signal_chain::{PcmPlacement, SampleSlot, SlotState};
use openutau_core::ustx::PartId;
use openutau_core::util::time_axis::TimeAxis;

const SAMPLE_RATE: f64 = 44100.0;
const CHANNELS: i32 = 2;

/// The index of the interleaved sample at a song time, as the mix lays them out.
fn sample_index(ms: f64) -> i32 {
    (ms * SAMPLE_RATE / 1000.0) as i32 * CHANNELS
}

/// What the audio of an envelope depends on besides the view: the part, the document revision
/// and the playback's waveform revision, which stand in for `RenderView` deliveries.
pub type EnvelopeKey = (PartId, u64, u64);

/// `WaveformEnvelope` with one lane: the outlines cover columns `[start, end)` of the grid,
/// with x = 0 at column `start`, and are rebuilt on zoom, on a new key or height, or when the
/// view leaves them.
#[derive(Default)]
pub struct WaveformEnvelope {
    outlines: Vec<Vec<(f64, f64)>>,
    start: i32,
    end: i32,
    key: Option<EnvelopeKey>,
    origin: f64,
    pixels_per_tick: f64,
    height: f64,
}

impl WaveformEnvelope {
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        time_axis: &TimeAxis,
        key: EnvelopeKey,
        origin: f64,
        pixels_per_tick: f64,
        height: f64,
        visible_start: i32,
        visible_end: i32,
        fill: impl FnOnce(&[f64]) -> Option<(Vec<f32>, Vec<f32>)>,
    ) {
        if pixels_per_tick != self.pixels_per_tick {
            // Zooming rebuilds every frame, so build only what is visible; the first scroll
            // afterwards builds the margins.
            self.build(time_axis, key, origin, pixels_per_tick, height, visible_start, visible_end, fill);
        } else if self.key != Some(key)
            || origin != self.origin
            || height != self.height
            || visible_start < self.start
            || visible_end > self.end
        {
            let margin = (visible_end - visible_start) / 2;
            self.build(time_axis, key, origin, pixels_per_tick, height, visible_start - margin, visible_end + margin, fill);
        }
    }

    /// The first column of the outlines and the outlines, in device pixels.
    pub fn outlines(&self) -> (i32, &[Vec<(f64, f64)>]) {
        (self.start, &self.outlines)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        &mut self,
        time_axis: &TimeAxis,
        key: EnvelopeKey,
        origin: f64,
        pixels_per_tick: f64,
        height: f64,
        start: i32,
        end: i32,
        fill: impl FnOnce(&[f64]) -> Option<(Vec<f32>, Vec<f32>)>,
    ) {
        *self = WaveformEnvelope { outlines: vec![], start, end, key: Some(key), origin, pixels_per_tick, height };
        if end <= start {
            return;
        }
        let edges = column_edges(time_axis, origin, pixels_per_tick, start, (end - start) as usize);
        if let Some((min, max)) = fill(&edges) {
            self.outlines = envelope_outlines(&min, &max, 0.0, height);
        }
    }
}

/// The song time of each column's left edge, `columns + 1` of them: column `k` covers the
/// ticks from `origin + k / pixels_per_tick`.
pub fn column_edges(time_axis: &TimeAxis, origin: f64, pixels_per_tick: f64, first_column: i32, columns: usize) -> Vec<f64> {
    (0..=columns).map(|i| time_axis.tick_pos_to_ms_pos(origin + (first_column as f64 + i as f64) / pixels_per_tick)).collect()
}

/// `FillColumns`: the mixed audio's min and max in each column, NaN where no phrase covers it
/// so the column stays blank; `None` without audio in the range.
pub fn fill_columns(edges: &[f64], phrases: &[(u64, f64, f64)], placements: &[PcmPlacement]) -> Option<(Vec<f32>, Vec<f32>)> {
    let columns = edges.len().checked_sub(1)?;
    let first_sample = sample_index(edges[0]).max(0);
    let sample_count = (sample_index(edges[columns]) - first_sample).max(0);
    if sample_count == 0 {
        return None;
    }
    let mut samples = vec![0.0f32; sample_count as usize];
    for placement in placements {
        let slot = SampleSlot::with_skip(
            placement.pos_ms,
            placement.dur_ms,
            0.0,
            placement.channels,
            Some(placement.pcm.clone()),
            SlotState::Ready,
        );
        slot.mix(first_sample, &mut samples);
    }

    let (mut column_min, mut column_max) = (vec![0.0f32; columns], vec![0.0f32; columns]);
    let mut last_value = 0.0;
    for i in 0..columns {
        let (from_ms, to_ms) = (edges[i], edges[i + 1]);
        let covered = phrases.iter().any(|&(_, start_ms, end_ms)| end_ms > from_ms && start_ms < to_ms);
        let s0 = (sample_index(from_ms) - first_sample).clamp(0, sample_count) as usize;
        let s1 = (sample_index(to_ms) - first_sample).clamp(0, sample_count) as usize;
        if !covered || from_ms < 0.0 {
            column_min[i] = f32::NAN;
            column_max[i] = f32::NAN;
            if s1 > 0 {
                last_value = samples[s1 - 1];
            }
            continue;
        }
        if s1 > s0 {
            let range = &samples[s0..s1];
            column_min[i] = range.iter().copied().fold(f32::MAX, f32::min);
            column_max[i] = range.iter().copied().fold(f32::MIN, f32::max);
            last_value = samples[s1 - 1];
        } else {
            // Zoomed in past one sample per column: hold the last sample.
            column_min[i] = last_value;
            column_max[i] = last_value;
        }
    }
    Some((column_min, column_max))
}

/// One filled outline per run of columns with audio, along the tops and back along the
/// bottoms, in whole pixel rows of the band from `y`, `height` tall, so quiet audio still
/// shows a line. Column `i` spans x `[i, i + 1)`.
pub fn envelope_outlines(min: &[f32], max: &[f32], y: f64, height: f64) -> Vec<Vec<(f64, f64)>> {
    if height < 1.0 {
        return vec![];
    }
    let columns = max.len();
    let row = |v: f32| (y + (0.5 - v as f64 * 0.5) * height).round();
    // Blank columns are skipped: `f64::clamp` panics on their NaN.
    let top: Vec<f64> = max.iter().map(|&v| if v.is_nan() { y } else { row(v).clamp(y, y + height - 1.0) }).collect();
    let bottom: Vec<f64> = min
        .iter()
        .zip(&top)
        .map(|(&v, &top)| if v.is_nan() { top } else { row(v).clamp(top + 1.0, y + height) })
        .collect();
    let mut outlines = Vec::new();
    let mut k = 0;
    while k < columns {
        if max[k].is_nan() {
            k += 1;
            continue;
        }
        let run_start = k;
        while k < columns && !max[k].is_nan() {
            k += 1;
        }
        let mut outline = vec![(run_start as f64, top[run_start])];
        for i in run_start..k {
            outline.push((i as f64, top[i]));
            outline.push((i as f64 + 1.0, top[i]));
        }
        for i in (run_start..k).rev() {
            outline.push((i as f64 + 1.0, bottom[i]));
            outline.push((i as f64, bottom[i]));
        }
        outlines.push(outline);
    }
    outlines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn columns_without_a_phrase_stay_blank_and_covered_ones_get_the_audio_range() {
        let edges = [0.0, 10.0, 20.0];
        let pcm: Vec<f32> = (0..(441 * 2)).map(|i| if i % 2 == 0 { 0.5 } else { -0.25 }).collect();
        let placement = PcmPlacement { pos_ms: 0.0, dur_ms: 10.0, channels: 2, pcm: Arc::new(pcm) };

        let (min, max) = fill_columns(&edges, &[(1, 0.0, 10.0)], &[placement]).unwrap();

        assert_eq!((min[0], max[0]), (-0.25, 0.5));
        assert!(min[1].is_nan() && max[1].is_nan());
    }

    #[test]
    fn silence_still_draws_a_one_pixel_line_in_the_middle() {
        let outlines = envelope_outlines(&[0.0], &[0.0], 0.0, 60.0);

        assert_eq!(outlines, vec![vec![(0.0, 30.0), (0.0, 30.0), (1.0, 30.0), (1.0, 31.0), (0.0, 31.0)]]);
    }

    #[test]
    fn blank_columns_split_the_outline_into_runs() {
        let outlines = envelope_outlines(&[0.0, f32::NAN, 0.0], &[0.0, f32::NAN, 0.0], 0.0, 60.0);

        assert_eq!(
            outlines,
            vec![
                vec![(0.0, 30.0), (0.0, 30.0), (1.0, 30.0), (1.0, 31.0), (0.0, 31.0)],
                vec![(2.0, 30.0), (2.0, 30.0), (3.0, 30.0), (3.0, 31.0), (2.0, 31.0)],
            ]
        );
    }
}
