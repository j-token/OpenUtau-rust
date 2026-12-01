//! `DiffSingerPitch.cs`: the pitch predictor in a voicebank's `dspitch` folder.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use openutau_core::ustx::USubbank;
use openutau_core::util::preferences;
use openutau_ml::onnx::OnnxRunnerChoice;
use openutau_render::{RenderPhrase, RenderPitchResult};

use crate::linguistic::LinguisticEncoder;
use crate::retake;
use crate::tensor::{NamedTensor, OnnxModel};
use crate::utils::{self, HEAD_FRAMES, PEXP, TAIL_FRAMES};

const DIFFUSION_TIMESTEPS: i64 = 1000;

pub struct DsPitch {
    encoder: LinguisticEncoder,
    pitch_model: OnnxModel,
}

impl DsPitch {
    pub fn new(root_path: &Path) -> anyhow::Result<DsPitch> {
        let (encoder, model_path) = LinguisticEncoder::load(root_path, "pitch", |config| config.pitch.as_ref())?;
        let pitch_model = OnnxModel::from_file(&model_path, OnnxRunnerChoice::Default)?;
        Ok(DsPitch { encoder, pitch_model })
    }

    pub fn frame_ms(&self) -> f32 {
        self.encoder.frame_ms
    }

    /// `retake_note_indexes` and `existing_pitch` together re-predict only the frames of the given
    /// notes (indexes into `phrase.notes`), keeping `existing_pitch` (MIDI tones) elsewhere.
    pub fn process(
        &self,
        phrase: &RenderPhrase,
        subbanks: &[Arc<USubbank>],
        pitch_steps_override: Option<f64>,
        fast_realtime: bool,
        retake_note_indexes: Option<&HashSet<usize>>,
        existing_pitch: Option<&[f32]>,
    ) -> anyhow::Result<RenderPitchResult> {
        let frame_ms = self.encoder.frame_ms;
        let start_ms = phrase.phones[0].position_ms - utils::head_ms(frame_ms as f64) as f64;
        self.encoder.check_symbols(phrase)?;
        let encoded = self.encoder.encode(phrase, !fast_realtime)?;
        let total_frames = encoded.total_frames;
        if encoded.x_masks.is_none() {
            anyhow::bail!("Sequence contains no matching element: \"x_masks\"");
        }

        let timeline = utils::padded_note_timeline(phrase, start_ms, frame_ms as f64, total_frames as i32, |p| self.encoder.is_vowel(p))?;
        let mut pitch = vec![60f32; total_frames];
        let mut retake = vec![true; total_frames];
        if let (Some(retake_notes), Some(existing)) = (retake_note_indexes, existing_pitch) {
            retake = retake::build_retake_frame_mask(&timeline.note_dur, &timeline.padded_to_real_note_index, Some(retake_notes), total_frames);
            let copied = total_frames.min(existing.len());
            pitch[..copied].copy_from_slice(&existing[..copied]);
        }

        let mut inputs = vec![
            encoded.encoder_out,
            NamedTensor::float_row("note_midi", timeline.note_midi),
            NamedTensor::int64_row("note_dur", timeline.note_dur.iter().map(|&d| d as i64).collect()),
            NamedTensor::int64_row("ph_dur", encoded.ph_dur.iter().map(|&d| d as i64).collect()),
            NamedTensor::float_row("pitch", pitch),
            NamedTensor::bool_row("retake", retake.clone()),
        ];
        let steps = pitch_steps_override.unwrap_or(preferences::get().diff_singer_steps_pitch as f64);
        let has_depth_input = self.pitch_model.input_names().iter().any(|name| name == "depth");
        inputs.extend(pitch_sampling_inputs(steps, has_depth_input, self.encoder.config.use_continuous_acceleration));

        if self.encoder.config.use_expr {
            let expr = match phrase.curves.iter().find(|(abbr, _)| abbr == PEXP) {
                Some((_, curve)) => utils::to_f32(utils::sample_curve(
                    phrase,
                    Some(curve),
                    1.0,
                    frame_ms as f64,
                    total_frames,
                    HEAD_FRAMES,
                    TAIL_FRAMES,
                    |x| (x / 100.0).clamp(0.0, 1.0),
                )),
                None => vec![1.0; total_frames],
            };
            inputs.push(NamedTensor::float_row("expr", expr));
        }
        if self.encoder.config.speakers.is_some() {
            inputs.push(self.encoder.speaker_embed_manager().phrase_speaker_embed_by_frame(
                phrase,
                subbanks,
                &encoded.ph_dur,
                frame_ms,
                total_frames,
                HEAD_FRAMES,
                TAIL_FRAMES,
            )?);
        }
        if self.encoder.config.use_note_rest {
            inputs.push(NamedTensor::bool_row("note_rest", timeline.note_rest));
        }

        self.pitch_model.verify_input_names(&inputs)?;
        let outputs = self.pitch_model.run(&inputs)?;
        let pitch_out = outputs.first().ok_or_else(|| anyhow::anyhow!("The pitch model has no output."))?.as_float()?.to_vec();
        Ok(pitch_result(phrase, start_ms, frame_ms, pitch_out, retake, retake_note_indexes.is_some()))
    }
}

/// Frame ticks relative to the phrase; when the frames end inside the phrase, one more point at
/// its end holds the last tone.
fn pitch_result(phrase: &RenderPhrase, start_ms: f64, frame_ms: f32, tones: Vec<f32>, retake: Vec<bool>, is_partial: bool) -> RenderPitchResult {
    let total_frames = tones.len();
    let frame_tick = |i: usize| phrase.time_axis.ms_pos_to_tick_pos(start_ms + (i as f32 * frame_ms) as f64);
    let mut ticks: Vec<f32> = (0..total_frames).map(|i| frame_tick(i) as f32 - phrase.position as f32).collect();
    let mut tones = tones;
    let mut retake = retake;
    let pitch_end = frame_tick(total_frames.saturating_sub(1)) - phrase.position;
    if pitch_end <= phrase.duration {
        ticks.push(phrase.duration as f32 + 1.0);
        tones.push(*tones.last().unwrap());
        retake.push(*retake.last().unwrap());
    }
    RenderPitchResult { ticks, tones, retake_mask: is_partial.then_some(retake), voiced: None }
}

/// Maps the requested sampling steps to the model inputs. Steps below 1 sample at a shallow depth
/// (0.5 is depth 0.5) when the model has a `depth` input.
pub fn pitch_sampling_inputs(steps: f64, has_depth_input: bool, use_continuous_acceleration: bool) -> Vec<NamedTensor> {
    if steps < 1.0 && has_depth_input {
        let depth = steps.clamp(0.01, 1.0);
        let sampling_steps = 1i64;
        if use_continuous_acceleration {
            return vec![NamedTensor::float("depth", &[1], vec![depth as f32]), NamedTensor::int64_scalar("steps", sampling_steps)];
        }
        let mut int64_depth = ((depth * DIFFUSION_TIMESTEPS as f64).round_ties_even() as i64).clamp(1, DIFFUSION_TIMESTEPS);
        let mut speedup = (int64_depth / sampling_steps).max(1);
        while int64_depth % speedup != 0 && speedup > 1 {
            speedup -= 1;
        }
        int64_depth = int64_depth / speedup * speedup;
        return vec![NamedTensor::int64_scalar("depth", int64_depth), NamedTensor::int64_scalar("speedup", speedup)];
    }
    if use_continuous_acceleration {
        let int_steps = steps.round_ties_even().max(1.0) as i64;
        return vec![NamedTensor::int64_scalar("steps", int_steps)];
    }
    vec![NamedTensor::int64_scalar("speedup", pitch_speedup(steps))]
}

fn pitch_speedup(steps: f64) -> i64 {
    let steps = steps.max(0.5);
    let mut speedup = (DIFFUSION_TIMESTEPS as f64 / steps).round_ties_even().max(1.0) as i64;
    while DIFFUSION_TIMESTEPS % speedup != 0 && speedup > 1 {
        speedup -= 1;
    }
    speedup
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_steps_pick_the_largest_speedup_dividing_1000() {
        assert_eq!(pitch_sampling_inputs(10.0, false, false), vec![NamedTensor::int64_scalar("speedup", 100)]);
        assert_eq!(pitch_sampling_inputs(3.0, true, false), vec![NamedTensor::int64_scalar("speedup", 250)]);
        assert_eq!(pitch_sampling_inputs(0.3, false, false), vec![NamedTensor::int64_scalar("speedup", 1000)]);
    }

    #[test]
    fn continuous_acceleration_rounds_steps_to_even() {
        assert_eq!(pitch_sampling_inputs(2.5, false, true), vec![NamedTensor::int64_scalar("steps", 2)]);
        assert_eq!(pitch_sampling_inputs(0.2, false, true), vec![NamedTensor::int64_scalar("steps", 1)]);
    }

    #[test]
    fn fractional_steps_use_a_shallow_depth_when_the_model_has_one() {
        assert_eq!(
            pitch_sampling_inputs(0.5, true, false),
            vec![NamedTensor::int64_scalar("depth", 500), NamedTensor::int64_scalar("speedup", 500)]
        );
        assert_eq!(
            pitch_sampling_inputs(0.001, true, true),
            vec![NamedTensor::float("depth", &[1], vec![0.01]), NamedTensor::int64_scalar("steps", 1)]
        );
    }
}
