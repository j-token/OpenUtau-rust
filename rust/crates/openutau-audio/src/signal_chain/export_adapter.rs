use crate::sample_provider::SampleProvider;

use super::{SignalSource, CHANNELS, SAMPLE_RATE};

const FADE_MILLISECONDS: i32 = 3;
const FADE_FRAMES: i32 = SAMPLE_RATE * FADE_MILLISECONDS / 1000;

/// Reads a fully rendered source for export. A bounded range always yields its full length
/// (padded with silence) and fades both edges.
pub struct ExportAdapter {
    source: Box<dyn SignalSource>,
    start_position: i32,
    end_position: i32,
    position: i32,
    /// Set when a read found an unready source; C# throws here, and `read` cannot return an error.
    failed: bool,
}

impl ExportAdapter {
    /// `end_ms` of `f64::INFINITY` exports until the source is exhausted.
    pub fn new(source: Box<dyn SignalSource>, start_ms: f64, end_ms: f64) -> Self {
        let start_position = (start_ms * SAMPLE_RATE as f64 / 1000.0) as i32 * CHANNELS;
        let end_position = if end_ms == f64::INFINITY { -1 } else { (end_ms * SAMPLE_RATE as f64 / 1000.0) as i32 * CHANNELS };
        ExportAdapter { source, start_position, end_position, position: start_position, failed: false }
    }

    /// True once a read met a source that was not ready ("All sources must be ready when
    /// exporting." in C#). The read returned 0 so the export stopped.
    pub fn failed(&self) -> bool {
        self.failed
    }

    fn apply_edge_fades(&self, buffer: &mut [f32], read_position: i32) {
        let start_frame = self.start_position / CHANNELS;
        let end_frame = self.end_position / CHANNELS;
        for (i, sample) in buffer.iter_mut().enumerate() {
            let frame = (read_position + i as i32) / CHANNELS;
            let fade_in = ((frame - start_frame) as f32 / (FADE_FRAMES as f32 - 1.0)).clamp(0.0, 1.0);
            let fade_out = ((end_frame - frame) as f32 - 1.0) / (FADE_FRAMES as f32 - 1.0);
            let gain = fade_in.min(fade_out.clamp(0.0, 1.0));
            if gain < 1.0 {
                *sample *= gain;
            }
        }
    }
}

impl SampleProvider for ExportAdapter {
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE as u32
    }

    fn channels(&self) -> usize {
        CHANNELS as usize
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        let mut count = buffer.len() as i32;
        if self.end_position >= 0 {
            count = count.min(self.end_position - self.position);
            if count <= 0 {
                return 0;
            }
        }
        let buffer = &mut buffer[..count as usize];
        buffer.fill(0.0);
        if !self.source.is_ready(self.position, count) {
            self.failed = true;
            return 0;
        }
        let read_position = self.position;
        let pos = self.source.mix(self.position, buffer);
        if self.end_position >= 0 {
            self.position += count;
            self.apply_edge_fades(buffer, read_position);
            return count as usize;
        }
        let n = (pos - self.position).max(0);
        self.position = pos;
        n as usize
    }
}
