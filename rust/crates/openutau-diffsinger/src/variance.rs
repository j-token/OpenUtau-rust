//! `DiffSingerVariance.cs`: the variance predictor in a voicebank's `dsvariance` folder, which
//! predicts energy, breathiness, voicing and tension for the acoustic model.

use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use openutau_core::ustx::USubbank;
use openutau_core::util::preferences;
use openutau_ml::onnx::OnnxRunnerChoice;
use openutau_render::RenderPhrase;
use parking_lot::Mutex;
use xxhash_rust::xxh64::xxh64;

use crate::cache::DiffSingerCache;
use crate::linguistic::LinguisticEncoder;
use crate::tensor::{self, NamedTensor, OnnxModel};
use crate::utils::{self, HEAD_FRAMES, TAIL_FRAMES};
use crate::variance_patch::{self, VariancePatchState, VariancePatchStateCache, VarianceResult};

const VARIANCE_PATCH_STATE_CAPACITY: usize = 16;
const CHANNELS: [&str; 4] = ["energy", "breathiness", "voicing", "tension"];

pub struct DsVariance {
    encoder: LinguisticEncoder,
    variance_hash: u64,
    variance_model: OnnxModel,
    patch_states: Mutex<VariancePatchStateCache>,
}

impl DsVariance {
    pub fn new(root_path: &Path) -> anyhow::Result<DsVariance> {
        let (encoder, model_path) = LinguisticEncoder::load(root_path, "variance", |config| config.variance.as_ref())?;
        let model_bytes = std::fs::read(&model_path).with_context(|| format!("Could not find file '{}'.", model_path.display()))?;
        let variance_hash = xxh64(&model_bytes, 0);
        let variance_model = OnnxModel::from_memory(&model_bytes, OnnxRunnerChoice::Default)?;
        Ok(DsVariance {
            encoder,
            variance_hash,
            variance_model,
            patch_states: Mutex::new(VariancePatchStateCache::new(VARIANCE_PATCH_STATE_CAPACITY)),
        })
    }

    pub fn frame_ms(&self) -> f32 {
        self.encoder.frame_ms
    }

    fn predicted_channels(&self) -> [bool; 4] {
        let config = &self.encoder.config;
        [config.predict_energy, config.predict_breathiness, config.predict_voicing, config.predict_tension]
    }

    pub fn process(&self, phrase: &RenderPhrase, subbanks: &[Arc<USubbank>]) -> anyhow::Result<VarianceResult> {
        let config = &self.encoder.config;
        let frame_ms = self.encoder.frame_ms;
        if config.predict_dur {
            self.encoder.check_symbols(phrase)?;
        }
        let encoded = self.encoder.encode(phrase, true)?;
        let total_frames = encoded.total_frames;

        let sample = |curve: Option<&[f32]>| {
            utils::to_f32(utils::sample_curve(phrase, curve, 0.0, frame_ms as f64, total_frames, HEAD_FRAMES, TAIL_FRAMES, |x| x * 0.01))
        };
        let tone_shift = sample(phrase.tone_shift.as_deref().map(Vec::as_slice));
        let pitch: Vec<f32> = sample(Some(&phrase.pitches)).iter().zip(&tone_shift).map(|(x, d)| x + d).collect();

        let predicted = self.predicted_channels();
        let num_variances = predicted.iter().filter(|&&p| p).count();
        let mut inputs = vec![encoded.encoder_out, NamedTensor::int64_row("ph_dur", encoded.ph_dur.iter().map(|&d| d as i64).collect())];
        let mut patch_key_inputs = inputs.clone();
        inputs.push(NamedTensor::float("pitch", &[1, total_frames as i64], pitch.clone()));
        let mut keyed = |tensor: NamedTensor, inputs: &mut Vec<NamedTensor>| {
            patch_key_inputs.push(tensor.clone());
            inputs.push(tensor);
        };
        for (name, _) in CHANNELS.iter().zip(predicted).filter(|(_, p)| *p) {
            keyed(NamedTensor::float(name, &[1, total_frames as i64], vec![0.0; total_frames]), &mut inputs);
        }
        keyed(NamedTensor::boolean("retake", &[1, total_frames as i64, num_variances as i64], vec![true; total_frames * num_variances]), &mut inputs);
        let steps = preferences::get().diff_singer_steps_variance;
        if config.use_continuous_acceleration {
            keyed(NamedTensor::int64_scalar("steps", steps as i64), &mut inputs);
        } else {
            keyed(NamedTensor::int64_scalar("speedup", speedup_dividing_1000(steps)), &mut inputs);
        }
        let mut speaker_embed = None;
        if config.speakers.is_some() {
            let embed = self.encoder.speaker_embed_manager().phrase_speaker_embed_by_frame(
                phrase,
                subbanks,
                &encoded.ph_dur,
                frame_ms,
                total_frames,
                HEAD_FRAMES,
                TAIL_FRAMES,
            )?;
            speaker_embed = Some(embed.as_float()?.to_vec());
            // A retake-able frame-level condition, like the pitch.
            inputs.push(embed);
        }

        let (tensor_cache, local_pitch_patch) = {
            let prefs = preferences::get();
            (prefs.diff_singer_tensor_cache, prefs.diff_singer_variance_local_pitch_patch)
        };
        let patch_key = (tensor_cache && local_pitch_patch).then(|| {
            let base_hash = DiffSingerCache::new(self.variance_hash, &patch_key_inputs).hash();
            variance_patch::build_state_key(base_hash, phrase.position, phrase.end)
        });
        // The final pipeline result is cached apart from raw predictor outputs.
        let mut result_cache_inputs = inputs.clone();
        result_cache_inputs.push(NamedTensor::int64_scalar("result_cache_version", 1));
        let result_cache = tensor_cache.then(|| DiffSingerCache::new(self.variance_hash, &result_cache_inputs));
        let cached_outputs = match &result_cache {
            Some(cache) => cache.load()?,
            None => None,
        };
        if let Some(outputs) = cached_outputs {
            let cached_result = self.parse_variance_result(&outputs, total_frames)?;
            if let Some(key) = patch_key {
                self.patch_states.lock().set(key, VariancePatchState { pitch, speaker_embed, result: cached_result.clone() });
            }
            return Ok(cached_result);
        }

        let mut previous = None;
        let mut retake_mask = None;
        if let Some(key) = patch_key {
            let mut states = self.patch_states.lock();
            let layout = VarianceResult { frame_ms, head_frames: HEAD_FRAMES, tail_frames: TAIL_FRAMES, total_frames, ..Default::default() };
            let cached_state = states.get(key).filter(|state| {
                variance_patch::is_metadata_compatible(&state.result, &layout)
                    && variance_patch::is_channel_layout_compatible(&state.result, total_frames, predicted[0], predicted[1], predicted[2], predicted[3])
            });
            if let Some(state) = cached_state {
                let pitch_mask = variance_patch::build_changed_frame_mask(&state.pitch, &pitch, 1e-4);
                let speaker_mask = variance_patch::build_changed_frame_mask_by_frame(
                    state.speaker_embed.as_deref().unwrap_or_default(),
                    speaker_embed.as_deref().unwrap_or_default(),
                    total_frames,
                    1e-4,
                );
                let mask: Vec<bool> = (0..total_frames)
                    .map(|i| pitch_mask.get(i).copied().unwrap_or(false) || speaker_mask.get(i).copied().unwrap_or(false))
                    .collect();
                if !mask.iter().any(|&m| m) {
                    return Ok(state.result.clone());
                }
                if !mask.iter().all(|&m| m) {
                    replace_variance_inputs_with_previous(&mut inputs, &state.result);
                    previous = Some(state.result.clone());
                }
                retake_mask = Some(mask);
            }
        }
        if let Some(mask) = &retake_mask {
            let values = variance_patch::expand_to_channels(mask, num_variances);
            let retake = inputs.iter_mut().find(|t| t.name == "retake").unwrap();
            *retake = NamedTensor::boolean("retake", &[1, total_frames as i64, num_variances as i64], values);
        }

        self.variance_model.verify_input_names(&inputs)?;
        let outputs = self.variance_model.run(&inputs)?;
        let mut result = self.parse_variance_result(&outputs, total_frames)?;
        if let (Some(previous), Some(mask)) = (&previous, &retake_mask) {
            let channel_mask = variance_patch::expand_to_channels(mask, num_variances);
            result = variance_patch::hard_compose(previous, &result, &channel_mask, num_variances);
        }
        if let Some(cache) = &result_cache {
            cache.save(&build_variance_outputs(&result))?;
            phrase.add_cache_file(Path::new(cache.filename()));
        }
        if let Some(key) = patch_key {
            self.patch_states.lock().set(key, VariancePatchState { pitch, speaker_embed, result: result.clone() });
        }
        Ok(result)
    }

    fn parse_variance_result(&self, outputs: &[NamedTensor], total_frames: usize) -> anyhow::Result<VarianceResult> {
        let predicted = self.predicted_channels();
        let channel = |index: usize| -> anyhow::Result<Option<Vec<f32>>> {
            if !predicted[index] {
                return Ok(None);
            }
            let name = format!("{}_pred", CHANNELS[index]);
            Ok(Some(tensor::find(outputs, &name)?.as_float()?.to_vec()))
        };
        Ok(VarianceResult {
            energy: channel(0)?,
            breathiness: channel(1)?,
            voicing: channel(2)?,
            tension: channel(3)?,
            frame_ms: self.encoder.frame_ms,
            head_frames: HEAD_FRAMES,
            tail_frames: TAIL_FRAMES,
            total_frames,
        })
    }
}

/// The largest speedup up to `1000 / steps` that divides 1000.
pub fn speedup_dividing_1000(steps: i32) -> i64 {
    let mut speedup = (1000 / steps as i64).max(1);
    while 1000 % speedup != 0 && speedup > 1 {
        speedup -= 1;
    }
    speedup
}

fn build_variance_outputs(result: &VarianceResult) -> Vec<NamedTensor> {
    [&result.energy, &result.breathiness, &result.voicing, &result.tension]
        .into_iter()
        .zip(CHANNELS)
        .filter_map(|(values, name)| values.as_ref().map(|values| NamedTensor::float_row(&format!("{name}_pred"), values.clone())))
        .collect()
}

fn replace_variance_inputs_with_previous(inputs: &mut [NamedTensor], previous: &VarianceResult) {
    let channels = [&previous.energy, &previous.breathiness, &previous.voicing, &previous.tension];
    for (name, values) in CHANNELS.iter().zip(channels) {
        let Some(values) = values else {
            continue;
        };
        let Some(input) = inputs.iter_mut().find(|t| t.name == *name) else {
            continue;
        };
        if input.data.len() != values.len() {
            continue;
        }
        *input = NamedTensor::float_row(name, values.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speedup_is_the_largest_divisor_of_1000_within_the_steps() {
        assert_eq!(speedup_dividing_1000(20), 50);
        assert_eq!(speedup_dividing_1000(3), 250);
        assert_eq!(speedup_dividing_1000(7), 125);
        assert_eq!(speedup_dividing_1000(2000), 1);
    }

    #[test]
    fn previous_channels_replace_the_zeroed_inputs() {
        let mut inputs = vec![NamedTensor::float("energy", &[1, 2], vec![0.0, 0.0]), NamedTensor::float("voicing", &[1, 3], vec![0.0; 3])];
        let previous = VarianceResult { energy: Some(vec![1.0, 2.0]), voicing: Some(vec![5.0, 6.0]), ..Default::default() };

        replace_variance_inputs_with_previous(&mut inputs, &previous);

        assert_eq!(inputs[0].as_float().unwrap(), &[1.0, 2.0]);
        assert_eq!(inputs[1].as_float().unwrap(), &[0.0, 0.0, 0.0]);
    }
}
