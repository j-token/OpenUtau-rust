use anyhow::Result;

use crate::sample_provider::SampleProvider;

use super::{AudioOutput, AudioOutputDevice, PlaybackState};

/// Output used before a device is opened and in headless runs; plays nothing.
pub struct DummyAudioOutput {
    volume: f32,
}

impl Default for DummyAudioOutput {
    fn default() -> Self {
        DummyAudioOutput { volume: 1.0 }
    }
}

impl AudioOutput for DummyAudioOutput {
    fn playback_state(&self) -> PlaybackState {
        PlaybackState::Stopped
    }

    fn device_number(&self) -> i32 {
        0
    }

    fn select_device(&mut self, _id: &str, _device_number: i32) -> Result<()> {
        Ok(())
    }

    fn init(&mut self, _provider: Box<dyn SampleProvider>) {}

    fn pause(&mut self) -> Result<()> {
        Ok(())
    }

    fn play(&mut self) -> Result<()> {
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        Ok(())
    }

    fn get_position(&mut self) -> i64 {
        0
    }

    fn get_output_devices(&self) -> Vec<AudioOutputDevice> {
        Vec::new()
    }

    fn volume(&self) -> f32 {
        self.volume
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
    }
}
