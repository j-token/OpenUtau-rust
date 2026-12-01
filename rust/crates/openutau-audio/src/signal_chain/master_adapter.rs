use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;

use crate::sample_provider::SampleProvider;

use super::{SignalSource, CHANNELS, SAMPLE_RATE};

/// Short edge fades prevent clicks without mixing audio past the playback end.
const FADE_MILLISECONDS: i32 = 3;
const FADE_FRAMES: i32 = SAMPLE_RATE * FADE_MILLISECONDS / 1000;

/// Hold state of a [`MasterAdapter`], read by the UI to place the playhead.
#[derive(Default)]
pub struct MasterStatus {
    waited: AtomicI32,
    is_waiting: AtomicBool,
}

impl MasterStatus {
    /// Interleaved samples of silence emitted while waiting for unready sources.
    pub fn waited(&self) -> i32 {
        self.waited.load(Ordering::Relaxed)
    }

    pub fn is_waiting(&self) -> bool {
        self.is_waiting.load(Ordering::Relaxed)
    }
}

pub struct MasterAdapter {
    source: Box<dyn SignalSource>,
    end_position: i32,
    position: i32,
    start_position: i32,
    status: Arc<MasterStatus>,
    /// Hold mode (default): while the source is not ready, emit silence and accumulate
    /// `waited` so the playhead stays put until the streaming render catches up.
    /// Passthrough mode (loop playback): missing audio is silence and the position advances, so
    /// the loop keeps its tempo and late audio pops in on the next pass.
    pub hold_when_unready: bool,
}

impl MasterAdapter {
    /// `end_ms` of `f64::INFINITY` plays until the source is exhausted.
    pub fn new(source: Box<dyn SignalSource>, end_ms: f64) -> Self {
        let end_position = if end_ms == f64::INFINITY { -1 } else { (end_ms * SAMPLE_RATE as f64 / 1000.0) as i32 * CHANNELS };
        MasterAdapter {
            source,
            end_position,
            position: 0,
            start_position: 0,
            status: Arc::new(MasterStatus::default()),
            hold_when_unready: true,
        }
    }

    pub fn status(&self) -> Arc<MasterStatus> {
        self.status.clone()
    }

    pub fn set_position(&mut self, position: i32) {
        self.position = position;
        self.start_position = position;
        self.status.waited.store(0, Ordering::Relaxed);
    }
}

impl SampleProvider for MasterAdapter {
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
        if self.hold_when_unready && !self.source.is_ready(self.position, count) {
            self.status.waited.fetch_add(count, Ordering::Relaxed);
            self.status.is_waiting.store(true, Ordering::Relaxed);
            return count as usize;
        }

        let read_position = self.position;
        let pos = self.source.mix(self.position, buffer);
        let n = (pos - self.position).max(0);
        self.position = pos;
        let start_frame = self.start_position / CHANNELS;
        let end_frame = self.end_position / CHANNELS;
        for i in 0..n {
            let frame = (read_position + i) / CHANNELS;
            let elapsed_frames = frame - start_frame;
            let mut gain = (elapsed_frames as f32 / (FADE_FRAMES as f32 - 1.0)).clamp(0.0, 1.0);
            if self.end_position >= 0 {
                let remaining_frames = end_frame - (read_position + i) / CHANNELS;
                if remaining_frames <= FADE_FRAMES {
                    gain = gain.min(((remaining_frames as f32 - 1.0) / (FADE_FRAMES - 1) as f32).clamp(0.0, 1.0));
                }
            }
            if gain < 1.0 {
                buffer[i as usize] *= gain;
            }
        }
        self.status.is_waiting.store(false, Ordering::Relaxed);
        n as usize
    }
}
