mod biquad_eq;
mod freeverb;
pub mod fx_presets;
mod simple_compressor;

pub use biquad_eq::BiquadEq;
pub use freeverb::Freeverb;
pub use simple_compressor::SimpleCompressor;

/// In-place effect over interleaved buffers of any length. State carries over between calls so
/// streaming and offline rendering produce the same output.
pub trait Effect: Send {
    fn process(&mut self, buffer: &mut [f32]);
    /// Drops time-domain state.
    fn reset(&mut self);
    fn is_bypassed(&self) -> bool;
}
