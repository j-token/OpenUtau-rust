//! The fallback tone for tracks without a usable singer (C# `Render/SineRenderer.cs`).

use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_core::ustx::{abbr, UExpressionDescriptor, UTrack};
use openutau_core::util::{music_math, preferences};

use crate::phrase::{RenderPhrase, PITCH_INTERVAL};
use crate::renderer::{RenderContext, RenderResult, Renderer};
use crate::renderers::apply_dynamics;

const SAMPLE_RATE: i32 = 44100;
const AMPLITUDE: f32 = 0.25;
const ATTACK_MS: f64 = 10.0;
const RELEASE_MS: f64 = 80.0;
const MAX_RELEASE_RATIO: f64 = 0.4;
const FRAME_SIZE: usize = 256;

pub const SINE: &str = "SINE";

pub struct SineRenderer;

static INSTANCE: Lazy<Arc<dyn Renderer>> = Lazy::new(|| Arc::new(SineRenderer));

impl SineRenderer {
    pub fn instance() -> Arc<dyn Renderer> {
        INSTANCE.clone()
    }

    pub fn is_fallback_active(track: &UTrack) -> bool {
        track.singer_ref.as_ref().map_or(true, |s| !s.found() || !s.loaded())
    }

    pub fn renderer_for(track: &UTrack) -> Option<Arc<dyn Renderer>> {
        (Self::is_fallback_active(track) && preferences::get().play_sine_when_no_singer).then(Self::instance)
    }

    pub(crate) fn synthesize(&self, phrase: &RenderPhrase, result: &RenderResult, total_samples: usize) -> Vec<f32> {
        let mut samples = vec![0f32; total_samples];
        let start_ms = result.position_ms - result.leading_ms;
        let pitch_start_tick = phrase.pitch_start_tick();
        let frame_count = total_samples / FRAME_SIZE + 2;
        let freq: Vec<f64> = (0..frame_count)
            .map(|i| {
                let pos_ms = start_ms + i as f64 * FRAME_SIZE as f64 / SAMPLE_RATE as f64 * 1000.0;
                let ticks = phrase.time_axis.ms_pos_to_tick_pos(pos_ms) - pitch_start_tick;
                let index = (ticks / PITCH_INTERVAL).clamp(0, phrase.pitches.len() as i32 - 1) as usize;
                music_math::tone_to_freq(phrase.pitches[index] as f64 * 0.01)
            })
            .collect();
        let attack_samples = (ATTACK_MS / 1000.0 * SAMPLE_RATE as f64).max(1.0);
        let release_samples =
            (RELEASE_MS / 1000.0 * SAMPLE_RATE as f64).min(total_samples as f64 * MAX_RELEASE_RATIO).max(attack_samples);
        let mut phase = 0.0;
        for (i, sample) in samples.iter_mut().enumerate() {
            let t = i as f64 / FRAME_SIZE as f64;
            let k = (t as usize).min(frame_count - 2);
            let f = freq[k] + (freq[k + 1] - freq[k]) * (t - k as f64);
            phase += 2.0 * std::f64::consts::PI * f / SAMPLE_RATE as f64;
            let fade = (i as f64 / attack_samples).min((total_samples - i) as f64 / release_samples).clamp(0.0, 1.0);
            *sample = (phase.sin() * AMPLITUDE as f64 * fade) as f32;
        }
        samples
    }
}

impl Renderer for SineRenderer {
    fn name(&self) -> &str {
        SINE
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        descriptor.abbr == abbr::DYN || descriptor.abbr == abbr::PITD
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        Ok(RenderResult {
            samples: None,
            leading_ms: phrase.leading_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: phrase.duration_ms + phrase.leading_ms,
        })
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let mut result = self.layout(phrase)?;
        let progress_info = format!("Track {}: sine tone", context.track_no + 1);
        context.progress.complete(0, &progress_info);
        let total_samples = (result.estimated_length_ms / 1000.0 * SAMPLE_RATE as f64).ceil();
        if total_samples <= 0.0 || context.cancellation.is_cancelled() {
            return Ok(result);
        }
        result.samples = Some(self.synthesize(phrase, &result, total_samples as usize));
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        apply_dynamics(phrase, &mut result);
        context.events.waveform_ready();
        Ok(result)
    }

    fn is_sine(&self) -> bool {
        true
    }
}
