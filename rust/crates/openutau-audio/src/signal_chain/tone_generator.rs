use std::f64::consts::PI;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::sample_provider::SampleProvider;

use super::SignalSource;

const SAMPLE_RATE: i32 = 44100;

/// Sine with linear attack and release, duplicated to both stereo channels.
#[derive(Clone, Debug)]
pub struct SineGenerator {
    pub freq: f64,
    gain: f32,
    attack_sample_count: f64,
    release_sample_count: f64,
    /// Frames of silence before the tone starts.
    start_sample_offset: i32,
    position: i32,
    release_position: i32,
    is_active: bool,
    is_playing: bool,
}

impl SineGenerator {
    pub fn new(freq: f64, gain: f32, attack_ms: i32, release_ms: i32) -> Self {
        Self::with_offset(freq, gain, attack_ms, release_ms, 0)
    }

    pub fn with_offset(freq: f64, gain: f32, attack_ms: i32, release_ms: i32, start_sample_offset: i32) -> Self {
        SineGenerator {
            freq,
            gain,
            // f32 arithmetic, as in C#.
            attack_sample_count: (attack_ms as f32 / 1000.0 * SAMPLE_RATE as f32) as f64,
            release_sample_count: (release_ms as f32 / 1000.0 * SAMPLE_RATE as f32) as f64,
            start_sample_offset: start_sample_offset.max(0),
            position: 0,
            release_position: 0,
            is_active: true,
            is_playing: true,
        }
    }

    pub fn is_active(&self) -> bool {
        self.is_active
    }

    pub fn is_playing(&self) -> bool {
        self.is_playing
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
    }

    /// Adds `buffer.len() / 2` frames. The gain is applied twice (here and in the sample), as in C#.
    pub fn read(&mut self, buffer: &mut [f32]) -> usize {
        let frames = buffer.len() / 2;
        for i in 0..frames {
            let sample = if (i as i32) < self.start_sample_offset { 0.0 } else { self.next_sample() };
            buffer[i * 2] += sample * self.gain;
            buffer[i * 2 + 1] += sample * self.gain;
        }
        self.start_sample_offset = (self.start_sample_offset - frames as i32).max(0);
        buffer.len()
    }

    fn next_sample(&mut self) -> f32 {
        let delta = 2.0 * PI * self.freq / SAMPLE_RATE as f64;
        let mut sample = (self.position as f64 * delta).sin();
        sample *= (self.position as f64 / self.attack_sample_count).clamp(0.0, 1.0);

        let mut release_envelope = 1.0;
        if !self.is_active {
            release_envelope = (1.0 - ((self.position - self.release_position) as f64 / self.release_sample_count)).clamp(0.0, 1.0);
        }
        sample *= release_envelope;
        if release_envelope < f64::from_bits(1) {
            self.is_playing = false;
        }

        self.position += 1;
        sample as f32 * self.gain
    }

    pub fn stop(&mut self) {
        if !self.is_active {
            return;
        }
        self.is_active = false;
        self.release_position = self.position;
    }
}

/// A one-shot preview tone (C# `SineGenerator` behind an `OffsetSampleProvider`): silence for
/// `delay_frames`, then the tone for `take_frames`.
pub struct DelayedTone {
    tone: SineGenerator,
    delay_frames: usize,
    take_frames: usize,
    position_frames: usize,
}

impl DelayedTone {
    pub fn new(tone: SineGenerator, delay_frames: usize, take_frames: usize) -> Self {
        DelayedTone { tone, delay_frames, take_frames, position_frames: 0 }
    }
}

impl SampleProvider for DelayedTone {
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE as u32
    }

    fn channels(&self) -> usize {
        2
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        let end = self.delay_frames + self.take_frames;
        let frames = (buffer.len() / 2).min(end - self.position_frames);
        buffer[..frames * 2].fill(0.0);
        let silent = frames.min(self.delay_frames.saturating_sub(self.position_frames));
        self.tone.read(&mut buffer[silent * 2..frames * 2]);
        self.position_frames += frames;
        frames * 2
    }
}

/// Polyphonic sine tones keyed by frequency.
///
/// The active set reproduces the iteration order of the C# `Dictionary<double, _>` (removed slots
/// are reused last-freed-first), because the order generators add into the buffer decides float
/// rounding. Capacity is reserved up front so starting tones on the audio thread does not allocate.
pub struct ToneGenerator {
    active: Vec<Option<SineGenerator>>,
    free_slots: Vec<usize>,
    inactive: Vec<SineGenerator>,
    gain: f32,
}

impl Default for ToneGenerator {
    fn default() -> Self {
        Self::new(0.4)
    }
}

impl ToneGenerator {
    pub fn new(gain: f32) -> Self {
        ToneGenerator { active: Vec::with_capacity(16), free_slots: Vec::with_capacity(16), inactive: Vec::with_capacity(16), gain }
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
        for generator in self.active.iter_mut().flatten().chain(self.inactive.iter_mut()) {
            generator.set_gain(gain);
        }
    }

    fn find(&self, freq: f64) -> Option<usize> {
        self.active.iter().position(|g| g.as_ref().is_some_and(|g| g.freq == freq))
    }

    fn insert(&mut self, generator: SineGenerator) {
        if let Some(index) = self.find(generator.freq) {
            if self.active[index].as_ref().is_some_and(|g| g.is_active) {
                return;
            }
            self.active[index] = Some(generator);
        } else if let Some(index) = self.free_slots.pop() {
            self.active[index] = Some(generator);
        } else {
            self.active.push(Some(generator));
        }
    }

    pub fn start_tone(&mut self, freq: f64) {
        self.insert(SineGenerator::new(freq, self.gain, 25, 25));
    }

    pub fn start_tone_with(&mut self, freq: f64, attack_ms: i32, release_ms: i32, start_sample_offset: i32) {
        self.insert(SineGenerator::with_offset(freq, self.gain, attack_ms, release_ms, start_sample_offset));
    }

    pub fn start_tones(&mut self, start_sample_offset: i32, tones: &[(f64, i32, i32)]) {
        for &(freq, attack_ms, release_ms) in tones {
            self.start_tone_with(freq, attack_ms, release_ms, start_sample_offset);
        }
    }

    pub fn end_tones(&mut self, freqs: &[f64]) {
        for &freq in freqs {
            self.end_tone(freq);
        }
    }

    pub fn end_tone(&mut self, freq: f64) {
        if let Some(index) = self.find(freq) {
            let mut generator = self.active[index].take().unwrap();
            generator.stop();
            self.inactive.push(generator);
            self.free_slots.push(index);
        }
        self.cleanup_tones();
    }

    pub fn end_all_tones(&mut self) {
        for mut generator in self.active.drain(..).flatten() {
            generator.stop();
            self.inactive.push(generator);
        }
        self.free_slots.clear();
        self.cleanup_tones();
    }

    fn cleanup_tones(&mut self) {
        self.inactive.retain(|g| g.is_playing);
    }
}

impl SignalSource for ToneGenerator {
    fn is_ready(&self, _position: i32, _count: i32) -> bool {
        true
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        for generator in self.active.iter_mut().flatten().chain(self.inactive.iter_mut()) {
            if generator.is_playing {
                generator.read(buffer);
            }
        }
        position + buffer.len() as i32
    }
}

/// A [`ToneGenerator`] that the UI starts and ends notes on while the audio thread mixes it.
#[derive(Clone, Default)]
pub struct SharedToneGenerator(pub Arc<Mutex<ToneGenerator>>);

impl SignalSource for SharedToneGenerator {
    fn is_ready(&self, _position: i32, _count: i32) -> bool {
        true
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        self.0.lock().mix(position, buffer)
    }
}
