use std::sync::Arc;

use arc_swap::ArcSwap;

use super::SignalSource;

/// Rendered pcm shared between the planner cache, slots and UI readers. Never written after
/// publication (C# `Frozen<float>`).
pub type Pcm = Arc<Vec<f32>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    /// No pcm yet. In hold mode playback waits for this slot.
    Pending,
    Ready,
    /// Render failed or was cancelled. Never blocks playback; contributes silence.
    Failed,
}

/// One immutable pcm placement (a phrase or a wave part) within a track.
///
/// Offsets are in source-sample units; `copies = 2 / channels` places a mono source into the
/// interleaved stereo transport by duplicating each sample into both channels.
#[derive(Clone, Debug)]
pub struct SampleSlot {
    pub offset: i32,
    /// Layout estimate in source samples, not the data length.
    pub estimated_length: i32,
    /// 1 (mono, duplicated to stereo) or 2.
    pub channels: i32,
    /// `offset_ms + estimated_length_ms`, for window filtering only.
    pub end_ms: f64,
    /// `None` unless `state` is Ready.
    pub data: Option<Pcm>,
    pub state: SlotState,
}

impl SampleSlot {
    pub fn pending(offset_ms: f64, estimated_length_ms: f64, channels: i32) -> Self {
        Self::with_skip(offset_ms, estimated_length_ms, 0.0, channels, None, SlotState::Pending)
    }

    pub fn new(offset_ms: f64, estimated_length_ms: f64, channels: i32, data: Option<Pcm>, state: SlotState) -> Self {
        Self::with_skip(offset_ms, estimated_length_ms, 0.0, channels, data, state)
    }

    pub fn with_skip(
        offset_ms: f64,
        estimated_length_ms: f64,
        skip_over_ms: f64,
        channels: i32,
        data: Option<Pcm>,
        state: SlotState,
    ) -> Self {
        SampleSlot {
            offset: ((offset_ms - skip_over_ms) * 44100.0 / 1000.0) as i32 * channels,
            estimated_length: (estimated_length_ms * 44100.0 / 1000.0) as i32 * channels,
            channels,
            end_ms: offset_ms + estimated_length_ms,
            data,
            state,
        }
    }

    pub fn has_samples(&self) -> bool {
        self.data.is_some()
    }

    /// Outside its window the transport does not depend on the slot. Inside, only Pending
    /// blocks: a Failed slot must never hold playback forever.
    pub fn is_ready(&self, position: i32, count: i32) -> bool {
        let copies = 2 / self.channels;
        position + count <= self.offset * copies
            || self.offset * copies + self.estimated_length * copies <= position
            || self.state != SlotState::Pending
    }

    /// A slot without data reads as silence through its estimated end in every mode: hold mode
    /// never mixes a Pending slot inside its window, and loop mode needs the silence so a pending
    /// phrase does not truncate the stream. Past the estimated end it reports `position` so the
    /// master can be seen as exhausted.
    pub fn mix(&self, position: i32, buffer: &mut [f32]) -> i32 {
        let count = buffer.len() as i32;
        let copies = 2 / self.channels;
        let Some(data) = &self.data else {
            if position + count <= self.offset * copies {
                return position + count;
            }
            let estimated_end = self.offset * copies + self.estimated_length * copies;
            if estimated_end <= position {
                return position;
            }
            return (position + count).min(estimated_end);
        };
        let start = position.max(self.offset * copies);
        let end = (position + count).min(self.offset * copies + data.len() as i32 * copies);
        for i in start..end {
            buffer[(i - position) as usize] += data[(i / copies - self.offset) as usize];
        }
        end
    }
}

/// Signal source over a set of slots. The planner swaps the slot array atomically; a mix call
/// loads it once, so it never observes a torn set, and the load takes no lock.
#[derive(Clone, Default)]
pub struct SlotMixSource {
    slots: Arc<ArcSwap<Vec<SampleSlot>>>,
}

impl SlotMixSource {
    pub fn current_slots(&self) -> Arc<Vec<SampleSlot>> {
        self.slots.load_full()
    }

    pub fn set_slots(&self, slots: Vec<SampleSlot>) {
        self.slots.store(Arc::new(slots));
    }
}

impl SignalSource for SlotMixSource {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        self.slots.load().iter().all(|slot| slot.is_ready(position, count))
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let slots = self.slots.load();
        slots.iter().map(|slot| slot.mix(position, buffer)).max().unwrap_or(0)
    }
}
