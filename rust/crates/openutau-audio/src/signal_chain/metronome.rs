use std::sync::Arc;

use openutau_core::util::TimeAxis;
use parking_lot::Mutex;

use super::{SignalSource, ToneGenerator, CHANNELS, SAMPLE_RATE};

const METRONOME_ATTACK_MS: i32 = 5;
const METRONOME_BEAT_RELEASE_MS: i32 = 10;
const METRONOME_BAR_RELEASE_MS: i32 = 10;
const ACCENT_FREQUENCY_OFFSET: f64 = 880.0;

/// Gain for a metronome volume preference in percent.
pub fn metronome_gain(volume_percent: i32) -> f32 {
    (volume_percent as f32 / 100.0).clamp(0.0, 1.0).sqrt()
}

/// The next metronome click as a bar/beat position.
#[derive(Clone, Debug)]
pub struct MetronomeScheduler {
    pub next_tick: i32,
    pub next_bar: i32,
    pub next_beat: i32,
    pub next_ms: f64,
}

impl Default for MetronomeScheduler {
    fn default() -> Self {
        MetronomeScheduler { next_tick: -1, next_bar: 0, next_beat: 0, next_ms: f64::NAN }
    }
}

impl MetronomeScheduler {
    pub fn is_scheduled(&self) -> bool {
        self.next_tick >= 0 && !self.next_ms.is_nan()
    }

    pub fn reset(&mut self, time_axis: &TimeAxis, tick: i32) {
        if tick < 0 {
            self.clear();
            return;
        }
        let (mut bar, mut beat, remaining_ticks) = time_axis.tick_pos_to_bar_beat(tick);
        if remaining_ticks > 0 {
            (bar, beat) = time_axis.next_bar_beat(bar, beat);
        }
        self.set_next(time_axis, bar, beat);
    }

    pub fn advance(&mut self, time_axis: &TimeAxis) {
        if self.next_tick < 0 {
            return;
        }
        let (bar, beat) = time_axis.next_bar_beat(self.next_bar, self.next_beat);
        self.set_next(time_axis, bar, beat);
    }

    pub fn skip_past(&mut self, time_axis: &TimeAxis, current_ms: f64) {
        while self.is_scheduled() && self.next_ms <= current_ms {
            self.advance(time_axis);
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn set_next(&mut self, time_axis: &TimeAxis, bar: i32, beat: i32) {
        self.next_bar = bar;
        self.next_beat = beat;
        self.next_tick = time_axis.bar_beat_to_tick_pos(bar, beat);
        self.next_ms = time_axis.tick_pos_to_ms_pos(self.next_tick as f64);
    }
}

struct MetronomeState {
    tone_generator: ToneGenerator,
    scheduler: MetronomeScheduler,
    playback_time_axis: Option<Arc<TimeAxis>>,
    gain: f32,
    last_gain: f32,
    enabled: bool,
    high_frequency: f64,
    low_frequency: f64,
}

/// Click track mixed into playback. Cloned handles share one engine: the UI reschedules it while
/// the audio thread mixes it, under a lock held for a few microseconds.
#[derive(Clone)]
pub struct MetronomeEngine {
    state: Arc<Mutex<MetronomeState>>,
}

impl MetronomeEngine {
    /// `gain` from [`metronome_gain`]; frequencies from the metronome high/low preferences.
    pub fn new(gain: f32, high_frequency: f64, low_frequency: f64) -> Self {
        let mut state = MetronomeState {
            tone_generator: ToneGenerator::new(gain),
            scheduler: MetronomeScheduler::default(),
            playback_time_axis: None,
            gain,
            last_gain: f32::NAN,
            enabled: false,
            high_frequency,
            low_frequency,
        };
        state.update_gain();
        MetronomeEngine { state: Arc::new(Mutex::new(state)) }
    }

    pub fn enabled(&self) -> bool {
        self.state.lock().enabled
    }

    pub fn set_gain(&self, gain: f32) {
        self.state.lock().gain = gain;
    }

    pub fn set_frequencies(&self, high_frequency: f64, low_frequency: f64) {
        let mut state = self.state.lock();
        state.high_frequency = high_frequency;
        state.low_frequency = low_frequency;
    }

    pub fn set_enabled(&self, enabled: bool, time_axis: Option<Arc<TimeAxis>>, tick: i32) {
        let mut state = self.state.lock();
        state.enabled = enabled;
        if !enabled {
            state.stop();
            return;
        }
        if let Some(time_axis) = time_axis.filter(|_| tick >= 0) {
            state.scheduler.reset(&time_axis, tick);
            state.playback_time_axis = Some(time_axis);
        }
    }

    pub fn stop(&self) {
        self.state.lock().stop();
    }

    pub fn start_playback(&self, time_axis: Arc<TimeAxis>, tick: i32) {
        let mut state = self.state.lock();
        state.tone_generator.end_all_tones();
        if state.enabled {
            state.scheduler.reset(&time_axis, tick);
        } else {
            state.scheduler.clear();
        }
        state.playback_time_axis = Some(time_axis);
    }

    pub fn update_schedule(&self, time_axis: Arc<TimeAxis>, tick: i32) {
        let mut state = self.state.lock();
        if !state.enabled {
            state.scheduler.clear();
            return;
        }
        state.scheduler.reset(&time_axis, tick);
        state.playback_time_axis = Some(time_axis);
    }
}

impl MetronomeState {
    fn stop(&mut self) {
        self.tone_generator.end_all_tones();
        self.scheduler.clear();
        self.playback_time_axis = None;
    }

    fn update_gain(&mut self) {
        if self.gain != self.last_gain {
            self.last_gain = self.gain;
            self.tone_generator.set_gain(self.gain);
        }
    }

    fn schedule_buffer(&mut self, position: i32, count: i32) {
        let Some(time_axis) = self.playback_time_axis.clone() else {
            return;
        };
        if !self.enabled || !self.scheduler.is_scheduled() {
            return;
        }
        let samples_per_second = (SAMPLE_RATE * CHANNELS) as f64;
        let buffer_start_ms = position as f64 * 1000.0 / samples_per_second;
        let buffer_end_ms = (position + count) as f64 * 1000.0 / samples_per_second;
        while self.scheduler.is_scheduled() && self.scheduler.next_ms < buffer_start_ms {
            self.scheduler.advance(&time_axis);
        }
        while self.scheduler.is_scheduled() && self.scheduler.next_ms < buffer_end_ms {
            let start_sample_offset = ((self.scheduler.next_ms - buffer_start_ms) * SAMPLE_RATE as f64 / 1000.0).round_ties_even() as i32;
            self.play_click(self.scheduler.next_beat == 0, start_sample_offset);
            self.scheduler.advance(&time_axis);
        }
    }

    fn play_click(&mut self, accent: bool, start_sample_offset: i32) {
        let (freq, release_ms, accent_release_ms) = if accent {
            (self.high_frequency, METRONOME_BAR_RELEASE_MS, METRONOME_BEAT_RELEASE_MS)
        } else {
            (self.low_frequency, METRONOME_BEAT_RELEASE_MS, METRONOME_BEAT_RELEASE_MS / 2)
        };
        let accent_freq = freq + ACCENT_FREQUENCY_OFFSET;
        self.tone_generator.start_tones(
            start_sample_offset,
            &[(freq, METRONOME_ATTACK_MS, release_ms), (accent_freq, METRONOME_ATTACK_MS, accent_release_ms)],
        );
        self.tone_generator.end_tones(&[freq, accent_freq]);
    }
}

impl SignalSource for MetronomeEngine {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        self.state.lock().tone_generator.is_ready(position, count)
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let mut state = self.state.lock();
        state.update_gain();
        state.schedule_buffer(position, buffer.len() as i32);
        state.tone_generator.mix(position, buffer)
    }
}
