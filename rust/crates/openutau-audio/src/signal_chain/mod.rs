//! The playback/export source graph.
//!
//! The graph is owned by whoever pulls from it (the audio callback or an export loop), so `mix`
//! takes `&mut self` and needs no lock. Controls that the UI changes while playing (fader volume
//! and pan, live Mix-FX parameters, phrase slots, metronome schedule) cross threads through
//! atomics, an atomically swapped slot array, or a short lock that the UI holds only briefly.

mod cross_synth;
pub mod effects;
mod export_adapter;
mod fader;
mod fft;
mod master_adapter;
mod metronome;
mod mix_fx_source;
mod mix_planner;
mod playback_mix;
mod sample_slot;
mod tone_generator;
mod wave_mix;

pub use cross_synth::stft_blend;
pub use export_adapter::ExportAdapter;
pub use fader::{Fader, FaderControl};
pub use fft::Fft;
pub use master_adapter::{MasterAdapter, MasterStatus};
pub use metronome::{metronome_gain, MetronomeEngine, MetronomeScheduler};
pub use mix_fx_source::{LiveMixFx, MixFxSource, EQ_MID_Q};
pub use mix_planner::{MixPlanner, PcmPlacement, SlotSpec};
pub use playback_mix::PlaybackMix;
pub use sample_slot::{Pcm, SampleSlot, SlotMixSource, SlotState};
pub use tone_generator::{DelayedTone, SharedToneGenerator, SineGenerator, ToneGenerator};
pub use wave_mix::WaveMix;

pub const SAMPLE_RATE: i32 = 44100;
pub const CHANNELS: i32 = 2;

/// Initial scratch size of sources that mix through a private buffer, large enough for common
/// device periods so the audio callback does not allocate. Larger blocks grow it once.
pub(crate) const SCRATCH_SAMPLES: usize = 8192;

/// Positions and counts are interleaved stereo samples at 44.1 kHz, as `int` in the C# original.
pub trait SignalSource: Send {
    fn is_ready(&self, position: i32, count: i32) -> bool;
    /// Adds samples for `[position, position + buffer.len())` to `buffer` and returns the end
    /// position of the audio it produced.
    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32;
}

impl<S: SignalSource + ?Sized> SignalSource for Box<S> {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        (**self).is_ready(position, count)
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        (**self).mix(position, buffer)
    }
}

pub(crate) fn ensure_len(buffer: &mut Vec<f32>, len: usize) {
    if buffer.len() < len {
        buffer.resize(len, 0.0);
    }
}
