//! Audio output devices (`OpenUtau.Core/Audio`). [`CpalAudioOutput`] replaces the MiniAudio and
//! SDL3 backends.

mod cpal_output;
mod dummy;

use anyhow::Result;

use crate::sample_provider::SampleProvider;

pub use cpal_output::CpalAudioOutput;
pub use dummy::DummyAudioOutput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub name: String,
    pub api: String,
    pub device_number: i32,
    /// Stable identifier stored in the playback device preference (`"{api}:{name}"`). It replaces
    /// the C# GUID built from MiniAudio's backend and device ids, so old preference values do not
    /// match and fall back to the first device.
    pub id: String,
}

impl std::fmt::Display for AudioOutputDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.api, self.name)
    }
}

pub trait AudioOutput {
    fn playback_state(&self) -> PlaybackState;
    fn device_number(&self) -> i32;
    fn select_device(&mut self, id: &str, device_number: i32) -> Result<()>;
    /// Replaces the playing source. Sources not at 44.1 kHz are resampled and mono is duplicated
    /// to stereo, as in C#.
    fn init(&mut self, provider: Box<dyn SampleProvider>);
    fn pause(&mut self) -> Result<()>;
    fn play(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    /// Bytes of 16-bit stereo audio played since `play` (the C# unit, which `PlaybackManager`
    /// divides by 4). Stops the output once the source has ended.
    fn get_position(&mut self) -> i64;
    fn get_output_devices(&self) -> Vec<AudioOutputDevice>;
    /// Linear output gain, 1 by default.
    fn volume(&self) -> f32;
    fn set_volume(&mut self, volume: f32);
    /// True once after the system default device changed or the default device stream failed,
    /// for `PlaybackManager` to stop playback as NAudio's `DefaultDeviceNotificationClient` and
    /// `OnWasapiPlaybackStopped` make it do.
    fn take_stop_request(&mut self) -> bool {
        false
    }
}
