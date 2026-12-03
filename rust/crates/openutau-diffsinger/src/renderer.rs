//! `DiffSingerRenderer.cs`: the acoustic model and vocoder, fed by the variance predictor.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail};
use once_cell::sync::Lazy;
use openutau_audio::format;
use openutau_audio::sample_provider::{read_all, VecSampleProvider, WdlResamplingProvider};
use openutau_core::ustx::{abbr, SingerRef, UExpressionDescriptor, UPhoneme, UProject, URenderSettings, USingerType, UTrack};
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use openutau_ml::onnx;
use openutau_ml::vocoder_config::DsVocoderConfig;
use openutau_render::renderers::{self, DIFFSINGER};
use openutau_render::{RenderContext, RenderPhrase, RenderPitchResult, RenderRealCurveResult, RenderResult, Renderer};
use parking_lot::Mutex;

use crate::cache::DiffSingerCache;
use crate::retake;
use crate::singer::DiffSingerSinger;
use crate::tensor::{NamedTensor, TensorData};
use crate::utils::{self, ENE, HEAD_FRAMES, PEXP, TAIL_FRAMES, VELC};
use crate::variance::speedup_dividing_1000;
use crate::variance_patch::VarianceResult;

const SUPPORTED_EXPRESSIONS: [&str; 11] =
    [abbr::DYN, abbr::PITD, abbr::GENC, abbr::CLR, abbr::BREC, abbr::VOIC, abbr::TENC, VELC, ENE, PEXP, abbr::SHFC];

/// Serializes DiffSinger renders.
static RENDER_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

pub struct DiffSingerRenderer;

fn ds_singer(phrase: &RenderPhrase) -> anyhow::Result<&DiffSingerSinger> {
    phrase
        .singer
        .as_ref()
        .and_then(|singer| singer.as_any().downcast_ref::<DiffSingerSinger>())
        .ok_or_else(|| anyhow!("Singer is not DiffSingerSinger."))
}

/// `ToString("F2")`: two decimals, exact midpoints rounded away from zero.
fn format_f2(value: f64) -> String {
    let scaled = value * 100.0;
    if scaled.fract().abs() == 0.5 {
        return format!("{:.2}", scaled.round() / 100.0);
    }
    format!("{value:.2}")
}

/// The wav cache of a render, named by the phrase hash and the sampling settings.
pub fn wav_cache_name(phrase_hash: u64, depth: f64, steps: i32) -> String {
    format!("ds-{phrase_hash:016x}-depth{}-steps{steps}.wav", format_f2(depth))
}

/// The real depth: the preference capped by the model's maximum when it has variable depth.
pub fn render_depth(config: &crate::config::DsConfig, preferred_depth: f64) -> anyhow::Result<f64> {
    if !config.use_variable_depth() {
        return Ok(1.0);
    }
    let max_depth = config.max_depth();
    if max_depth < 0.0 {
        bail!("Max depth is unset or is negative.");
    }
    Ok(preferred_depth.min(max_depth))
}

/// The acoustic model's sampling inputs for the depth and steps of a render.
pub fn acoustic_sampling_inputs(config: &crate::config::DsConfig, depth: f64, steps: i32) -> Vec<NamedTensor> {
    let mut inputs = Vec::new();
    if config.use_continuous_acceleration {
        if config.use_variable_depth() {
            inputs.push(NamedTensor::float("depth", &[1], vec![depth as f32]));
        }
        inputs.push(NamedTensor::int64_scalar("steps", steps as i64));
        return inputs;
    }
    let speedup = if config.use_variable_depth() {
        let mut int64_depth = (depth * 1000.0).round_ties_even() as i64;
        let speedup = (int64_depth / steps as i64).max(1);
        // The depth must be a multiple of the speedup.
        int64_depth = int64_depth / speedup * speedup;
        inputs.push(NamedTensor::int64_scalar("depth", int64_depth));
        speedup
    } else {
        speedup_dividing_1000(steps)
    };
    inputs.push(NamedTensor::int64_scalar("speedup", speedup));
    inputs
}

/// The mel specification checks between the acoustic model and the vocoder.
pub fn check_mel_specs(acoustic: &crate::config::DsConfig, vocoder: &DsVocoderConfig) -> anyhow::Result<()> {
    let max_bins = DsVocoderConfig::MAX_MEL_BINS;
    if vocoder.num_mel_bins < 1 || vocoder.num_mel_bins > max_bins {
        bail!("Vocoder num_mel_bins must be between 1 and {max_bins}, but got {}", vocoder.num_mel_bins);
    }
    if acoustic.num_mel_bins < 1 || acoustic.num_mel_bins > max_bins {
        bail!("Acoustic model num_mel_bins must be between 1 and {max_bins}, but got {}", acoustic.num_mel_bins);
    }
    if vocoder.mel_base != "10" && vocoder.mel_base != "e" {
        bail!("Mel base must be \"10\" or \"e\", but got \"{}\" from vocoder", vocoder.mel_base);
    }
    if acoustic.mel_base() != "10" && acoustic.mel_base() != "e" {
        bail!("Mel base must be \"10\" or \"e\", but got \"{}\" from acoustic model", acoustic.mel_base());
    }
    if vocoder.mel_scale != "slaney" && vocoder.mel_scale != "htk" {
        bail!("Mel scale must be \"slaney\" or \"htk\", but got \"{}\" from vocoder", vocoder.mel_scale);
    }
    if acoustic.mel_scale() != "slaney" && acoustic.mel_scale() != "htk" {
        bail!("Mel scale must be \"slaney\" or \"htk\", but got \"{}\" from acoustic model", acoustic.mel_scale());
    }
    if vocoder.sample_rate != acoustic.sample_rate {
        bail!("Vocoder and acoustic model has mismatching sample rate ({} != {})", vocoder.sample_rate, acoustic.sample_rate);
    }
    if vocoder.hop_size != acoustic.hop_size {
        bail!("Vocoder and acoustic model has mismatching hop size ({} != {})", vocoder.hop_size, acoustic.hop_size);
    }
    if vocoder.win_size != acoustic.win_size {
        bail!("Vocoder and acoustic model has mismatching win size ({} != {})", vocoder.win_size, acoustic.win_size);
    }
    if vocoder.fft_size != acoustic.fft_size {
        bail!("Vocoder and acoustic model has mismatching FFT size ({} != {})", vocoder.fft_size, acoustic.fft_size);
    }
    if vocoder.num_mel_bins != acoustic.num_mel_bins {
        bail!("Vocoder and acoustic model has mismatching mel bins ({} != {})", vocoder.num_mel_bins, acoustic.num_mel_bins);
    }
    if (vocoder.mel_fmin - acoustic.mel_fmin).abs() > 1e-5 {
        bail!("Vocoder and acoustic model has mismatching fmin ({} != {})", vocoder.mel_fmin, acoustic.mel_fmin);
    }
    if (vocoder.mel_fmax - acoustic.mel_fmax).abs() > 1e-5 {
        bail!("Vocoder and acoustic model has mismatching fmax ({} != {})", vocoder.mel_fmax, acoustic.mel_fmax);
    }
    // A different mel base is converted; a different mel scale cannot be.
    if vocoder.mel_scale != acoustic.mel_scale() {
        bail!("Vocoder and acoustic model has mismatching mel scale ({} != {})", vocoder.mel_scale, acoustic.mel_scale());
    }
    Ok(())
}

/// The factor converting a log mel of the acoustic model's base to the vocoder's; `None` when the
/// bases match.
pub fn mel_base_factor(vocoder_base: &str, acoustic_base: &str) -> anyhow::Result<Option<f32>> {
    match (vocoder_base, acoustic_base) {
        (v, a) if v == a => Ok(None),
        ("e", "10") => Ok(Some(2.30259)),
        ("10", "e") => Ok(Some(0.434294)),
        _ => bail!("This should never happen"),
    }
}

/// GENC 100 is 12 semitones of formant shift; positive GENC shifts down. The scales come from the
/// key shift range the acoustic model was trained with.
pub fn gender_scales(range: &[f32]) -> (f32, f32) {
    let positive_scale = if range[1] == 0.0 { 0.0 } else { 12.0 / range[1] / 100.0 };
    let negative_scale = if range[0] == 0.0 { 0.0 } else { -12.0 / range[0] / 100.0 };
    (positive_scale, negative_scale)
}

impl DiffSingerRenderer {
    pub fn new() -> DiffSingerRenderer {
        DiffSingerRenderer
    }

    fn invoke_diffsinger(&self, phrase: &RenderPhrase, depth: f64, steps: i32, context: &RenderContext) -> anyhow::Result<Option<Vec<f32>>> {
        let singer = ds_singer(phrase)?;
        let config = &singer.ds_config;
        let is_unset = |value: &Option<String>| value.as_deref().map_or(true, str::is_empty);
        if is_unset(&config.vocoder) || is_unset(&config.acoustic) || is_unset(&config.phonemes) {
            if let Some(error) = singer.error_list().first() {
                bail!("{error}");
            }
            bail!("Invalid dsconfig.yaml. Please ensure that dsconfig.yaml contains keys \"vocoder\", \"acoustic\" and \"phonemes\".");
        }

        let vocoder = singer.vocoder()?;
        check_mel_specs(config, &vocoder.config)?;
        let (acoustic_model, acoustic_hash) = singer.acoustic_model()?;
        let frame_ms = vocoder.frame_ms();
        let frame_ms_f64 = frame_ms as f64;
        let sample = |curve: Option<&[f32]>, default_value: f64, convert: &dyn Fn(f64) -> f64, length: usize| {
            utils::sample_curve(phrase, curve, default_value, frame_ms_f64, length, HEAD_FRAMES, TAIL_FRAMES, convert)
        };

        let segments = utils::padded_segments(phrase, frame_ms_f64, HEAD_FRAMES, TAIL_FRAMES);
        let tokens = segments.iter().map(|s| singer.phoneme_tokenize(&s.phoneme)).collect::<anyhow::Result<Vec<i64>>>()?;
        let durations = utils::padded_phone_durations(phrase, frame_ms_f64, HEAD_FRAMES, TAIL_FRAMES)?;
        let total_frames = durations.iter().sum::<i32>() as usize;
        let f0 = utils::to_f32(sample(Some(&phrase.pitches), 0.0, &|x| music_math::tone_to_freq(x * 0.01), total_frames));
        let tone_shift = sample(phrase.tone_shift.as_deref().map(Vec::as_slice), 0.0, &|x| x, total_frames);
        let shifted_f0: Vec<f32> = f0.iter().zip(&tone_shift).map(|(x, d)| x * 2f64.powf(d / 1200.0) as f32).collect();

        let mut inputs = vec![
            NamedTensor::int64_row("tokens", tokens),
            NamedTensor::int64_row("durations", durations.iter().map(|&d| d as i64).collect()),
            NamedTensor::float_row("f0", if vocoder.config.pitch_controllable { shifted_f0 } else { f0.clone() }),
        ];
        inputs.extend(acoustic_sampling_inputs(config, depth, steps));
        if config.use_lang_id {
            let language_ids = utils::padded_language_ids(phrase, frame_ms_f64, HEAD_FRAMES, TAIL_FRAMES, |phoneme| {
                singer.language_ids.get(utils::phoneme_language(phoneme)).copied().unwrap_or(0)
            });
            inputs.push(NamedTensor::int64_row("languages", language_ids));
        }
        if config.speakers.is_some() {
            inputs.push(singer.speaker_embed_manager().phrase_speaker_embed_by_frame(
                phrase,
                singer.subbank_list(),
                &durations,
                frame_ms,
                total_frames,
                HEAD_FRAMES,
                TAIL_FRAMES,
            )?);
        }
        if config.use_key_shift_embed {
            let range = config
                .random_pitch_shifting_range
                .as_deref()
                .filter(|range| range.len() >= 2)
                .ok_or_else(|| anyhow!("\"augmentation_args.random_pitch_shifting.range\" is missing in dsconfig.yaml"))?;
            let (positive_scale, negative_scale) = gender_scales(range);
            let gender = sample(
                phrase.gender.as_deref().map(Vec::as_slice),
                0.0,
                &|x| if x < 0.0 { -x * positive_scale as f64 } else { -x * negative_scale as f64 },
                total_frames,
            );
            inputs.push(NamedTensor::float_row("gender", utils::to_f32(gender)));
        }
        if config.use_speed_embed {
            let velocity = match phrase.curves.iter().find(|(abbr, _)| abbr == VELC) {
                Some((_, curve)) => utils::to_f32(sample(Some(curve), 1.0, &|x| 2f64.powf((x - 100.0) / 100.0), total_frames)),
                None => vec![1.0; total_frames],
            };
            inputs.push(NamedTensor::float_row("velocity", velocity));
        }
        if config.use_breathiness_embed || config.use_energy_embed || config.use_voicing_embed || config.use_tension_embed {
            if !singer.has_variance_predictor() {
                bail!("This singer has no variance predictor but its acoustic model requires one.");
            }
            if context.cancellation.is_cancelled() {
                return Ok(None);
            }
            let variance = singer.variance_predictor()?.ok_or_else(|| anyhow!("This singer has no variance predictor."))?;
            let variance_result = variance.process(phrase, singer.subbank_list())?;
            if let Some(events) = context.phrase_events {
                events.report_real_curves(&build_rendered_real_curves(phrase, &variance_result));
            }
            let channels: [(bool, &str, &str, Option<&[f32]>, &Option<Vec<f32>>); 4] = [
                (config.use_energy_embed, "energy", ENE, phrase.curves.iter().find(|(abbr, _)| abbr == ENE).map(|(_, c)| c.as_slice()), &variance_result.energy),
                (config.use_breathiness_embed, "breathiness", abbr::BREC, phrase.breathiness.as_deref().map(Vec::as_slice), &variance_result.breathiness),
                (config.use_voicing_embed, "voicing", abbr::VOIC, phrase.voicing.as_deref().map(Vec::as_slice), &variance_result.voicing),
                (config.use_tension_embed, "tension", abbr::TENC, phrase.tension.as_deref().map(Vec::as_slice), &variance_result.tension),
            ];
            for (is_used, name, curve_abbr, user_curve, predicted) in channels {
                if !is_used {
                    continue;
                }
                let user = utils::to_f32(sample(user_curve, 0.0, &|x| x, total_frames));
                let Some(predicted) = predicted else {
                    bail!("The parameter \"{name}\" required by acoustic model is not found in variance predictions.");
                };
                let predicted = utils::resample_padded_curve(
                    predicted,
                    total_frames,
                    variance_result.head_frames,
                    variance_result.tail_frames,
                    HEAD_FRAMES,
                    TAIL_FRAMES,
                    variance_result.frame_ms,
                    frame_ms,
                )
                .unwrap_or_default();
                let values = predicted.iter().zip(&user).map(|(&p, &u)| utils::apply_variance_delta(curve_abbr, p, u)).collect();
                inputs.push(NamedTensor::float_row(name, values));
            }
        }

        acoustic_model.verify_input_names(&inputs)?;
        let tensor_cache = preferences::get().diff_singer_tensor_cache;
        let acoustic_cache = tensor_cache.then(|| DiffSingerCache::new(acoustic_hash, &inputs));
        let Some(acoustic_outputs) = run_cached(acoustic_cache.as_ref(), phrase, context, || acoustic_model.run(&inputs))? else {
            return Ok(None);
        };
        let mut mel = acoustic_outputs.into_iter().next().ok_or_else(|| anyhow!("The acoustic model has no output."))?;
        if let (Some(k), TensorData::Float(values)) = (mel_base_factor(&vocoder.config.mel_base, config.mel_base())?, &mut mel.data) {
            values.iter_mut().for_each(|v| *v *= k);
        }
        mel.name = "mel".into();

        let vocoder_inputs = vec![mel, NamedTensor::float_row("f0", f0)];
        let vocoder_cache = tensor_cache.then(|| DiffSingerCache::new(vocoder.hash, &vocoder_inputs));
        let Some(vocoder_outputs) = run_cached(vocoder_cache.as_ref(), phrase, context, || vocoder.model.run(&vocoder_inputs))? else {
            return Ok(None);
        };
        let samples_tensor = vocoder_outputs.first().ok_or_else(|| anyhow!("The vocoder has no output."))?;
        if !samples_tensor.has_shape(&[1, -1]) {
            bail!("The shape of vocoder output should be (1, length), but the actual shape is {}", samples_tensor.shape_string());
        }
        let samples = samples_tensor.as_float()?.to_vec();
        if vocoder.config.sample_rate != 44100 {
            return Ok(Some(resample_to_44100(samples, vocoder.config.sample_rate as u32)));
        }
        Ok(Some(samples))
    }

    /// C# `LoadRenderedPitch(phrase, pitchSteps, fastRealtime)`.
    pub fn load_rendered_pitch_with(&self, phrase: &RenderPhrase, pitch_steps: Option<f64>, fast_realtime: bool) -> anyhow::Result<RenderPitchResult> {
        let singer = ds_singer(phrase)?;
        if !singer.has_pitch_predictor() {
            bail!("This singer has no pitch predictor.");
        }
        let predictor = singer.pitch_predictor()?.ok_or_else(|| anyhow!("This singer has no pitch predictor."))?;
        predictor.process(phrase, singer.subbank_list(), pitch_steps, fast_realtime, None, None)
    }

    /// Re-predicts the pitch of the notes starting at `selected_note_positions` (absolute ticks)
    /// and keeps the phrase's pitch elsewhere. `None` when only notes without phonemes are selected.
    pub fn load_rendered_pitch_selected(
        &self,
        phrase: &RenderPhrase,
        selected_note_positions: &HashSet<i32>,
        pitch_steps: Option<f64>,
        fast_realtime: bool,
    ) -> anyhow::Result<Option<RenderPitchResult>> {
        let singer = ds_singer(phrase)?;
        if !singer.has_pitch_predictor() {
            bail!("This singer has no pitch predictor.");
        }
        // A failed note stays in phrase.notes as pitch context but owns no frames, so selecting it
        // must not produce an all-false retake mask.
        let included_notes = utils::notes_for_pitch(phrase);
        let note_relative_positions: Vec<i32> = included_notes.iter().map(|note| note.position).collect();
        let included_retake = retake::map_selected_positions_to_note_indexes(phrase.position, &note_relative_positions, Some(selected_note_positions));
        let predictor = singer.pitch_predictor()?.ok_or_else(|| anyhow!("This singer has no pitch predictor."))?;
        if selected_note_positions.is_empty() || included_retake.len() == included_notes.len() {
            return predictor.process(phrase, singer.subbank_list(), pitch_steps, fast_realtime, None, None).map(Some);
        }
        if included_retake.is_empty() {
            return Ok(None);
        }
        let retake_note_indexes: HashSet<usize> = included_notes
            .iter()
            .enumerate()
            .filter(|(i, _)| included_retake.contains(i))
            .filter_map(|(_, note)| phrase.notes.iter().position(|n| std::ptr::eq(n, *note)))
            .collect();
        let frame_ms = predictor.frame_ms() as f64;
        let ph_dur = utils::padded_phone_durations(phrase, frame_ms, HEAD_FRAMES, TAIL_FRAMES)?;
        let total_frames = ph_dur.iter().sum::<i32>() as usize;
        let existing_pitch =
            utils::to_f32(utils::sample_curve(phrase, Some(&phrase.pitches), 0.0, frame_ms, total_frames, HEAD_FRAMES, TAIL_FRAMES, |x| x * 0.01));
        predictor.process(phrase, singer.subbank_list(), pitch_steps, fast_realtime, Some(&retake_note_indexes), Some(&existing_pitch)).map(Some)
    }

    /// C# `LoadRenderedRealCurves`, with its errors.
    pub fn try_load_rendered_real_curves(&self, phrase: &RenderPhrase) -> anyhow::Result<Vec<RenderRealCurveResult>> {
        if !preferences::get().diff_singer_tensor_cache {
            bail!("Please enable DiffSinger tensor cache and re-render the phrase to display correct base curves.");
        }
        let singer = ds_singer(phrase)?;
        if !singer.has_variance_predictor() {
            return Ok(Vec::new());
        }
        let variance = singer.variance_predictor()?.ok_or_else(|| anyhow!("This singer has no variance predictor."))?;
        let result = variance.process(phrase, singer.subbank_list())?;
        Ok(build_rendered_real_curves(phrase, &result))
    }
}

impl Default for DiffSingerRenderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Loads the outputs from the tensor cache or runs the model and caches them. `None` when the
/// render was cancelled before the run.
fn run_cached(
    cache: Option<&DiffSingerCache>,
    phrase: &RenderPhrase,
    context: &RenderContext,
    run: impl FnOnce() -> anyhow::Result<Vec<NamedTensor>>,
) -> anyhow::Result<Option<Vec<NamedTensor>>> {
    if let Some(outputs) = cache.map(DiffSingerCache::load).transpose()?.flatten() {
        return Ok(Some(outputs));
    }
    if context.cancellation.is_cancelled() {
        return Ok(None);
    }
    let outputs = run()?;
    if let Some(cache) = cache {
        cache.save(&outputs)?;
        phrase.add_cache_file(Path::new(cache.filename()));
    }
    Ok(Some(outputs))
}

/// C# resamples with NWaves; this uses the WDL resampler the rest of the port uses.
fn resample_to_44100(samples: Vec<f32>, sample_rate: u32) -> Vec<f32> {
    let source = VecSampleProvider::new(Arc::new(samples), sample_rate, 1);
    let mut resampler = WdlResamplingProvider::new(source, 44100);
    read_all(&mut resampler, 44100)
}

/// The predicted variance curves with the user's deltas, normalized to [0, 1] for display.
pub fn build_rendered_real_curves(phrase: &RenderPhrase, result: &VarianceResult) -> Vec<RenderRealCurveResult> {
    let frame_ms = result.frame_ms;
    let start_ms = phrase.position_ms - (result.head_frames as f32 * frame_ms) as f64;
    let ene_curve = phrase.curves.iter().find(|(abbr, _)| abbr == ENE).map(|(_, c)| c.as_slice()).unwrap_or(&[]);
    let decibels = |x: f32| x.clamp(-96.0, 0.0) / 96.0 + 1.0;
    let tension = |x: f32| x.clamp(-10.0, 10.0) / 20.0 + 0.5;
    let curves: [(&str, &Option<Vec<f32>>, Option<&[f32]>, &dyn Fn(f32) -> f32); 4] = [
        (ENE, &result.energy, Some(ene_curve), &decibels),
        (abbr::BREC, &result.breathiness, phrase.breathiness.as_deref().map(Vec::as_slice), &decibels),
        (abbr::VOIC, &result.voicing, phrase.voicing.as_deref().map(Vec::as_slice), &decibels),
        (abbr::TENC, &result.tension, phrase.tension.as_deref().map(Vec::as_slice), &tension),
    ];
    curves
        .into_iter()
        .map(|(curve_abbr, real_curve, user_curve, normalize)| {
            let real_curve = real_curve.as_deref().unwrap_or(&[]);
            if real_curve.is_empty() {
                return RenderRealCurveResult { abbr: curve_abbr.into(), ticks: vec![], values: vec![] };
            }
            let delta = utils::to_f32(utils::sample_curve(
                phrase,
                user_curve,
                0.0,
                frame_ms as f64,
                real_curve.len(),
                result.head_frames,
                result.tail_frames,
                |x| x,
            ));
            RenderRealCurveResult {
                abbr: curve_abbr.into(),
                ticks: (0..real_curve.len())
                    .map(|i| phrase.time_axis.ms_pos_to_tick_pos(start_ms + (i as f32 * frame_ms) as f64) as f32 - phrase.position as f32)
                    .collect(),
                values: real_curve.iter().zip(&delta).map(|(&p, &u)| normalize(utils::variance_delta(curve_abbr, p, u))).collect(),
            }
        })
        .collect()
}

/// Curve edits that change the displayed real curves without a re-render.
pub fn should_refresh_real_curves_on_curve_edit(curve_abbr: &str) -> bool {
    curve_abbr == ENE || curve_abbr == abbr::BREC || curve_abbr == abbr::VOIC || curve_abbr == abbr::TENC
}

impl Renderer for DiffSingerRenderer {
    fn name(&self) -> &str {
        DIFFSINGER
    }

    fn singer_type(&self) -> USingerType {
        USingerType::DiffSinger
    }

    fn supports_render_pitch(&self) -> bool {
        true
    }

    fn supports_real_curve(&self) -> bool {
        true
    }

    fn supports_phoneme_envelope(&self) -> bool {
        false
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        SUPPORTED_EXPRESSIONS.contains(&descriptor.abbr.as_str()) || utils::voice_color_subbank(&descriptor.abbr).is_some()
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        let frame_ms = ds_singer(phrase)?.ds_config.frame_ms() as f64;
        let head_ms = utils::head_ms(frame_ms) as f64;
        let tail_ms = utils::tail_ms(frame_ms) as f64;
        Ok(RenderResult {
            samples: None,
            leading_ms: head_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: head_ms + phrase.duration_ms + tail_ms,
        })
    }

    fn phrase_padding(&self, singer: Option<&SingerRef>, _phonemes: &[&UPhoneme]) -> (f64, f64) {
        let Some(singer) = singer.and_then(|s| s.as_any().downcast_ref::<DiffSingerSinger>()) else {
            return (0.0, 0.0);
        };
        let frame_ms = singer.ds_config.frame_ms() as f64;
        (utils::head_ms(frame_ms) as f64, utils::tail_ms(frame_ms) as f64)
    }

    /// Opt-in (piano roll toggle): merging changes how the model sees a passage.
    fn should_merge_phrases(&self, _project: &UProject, track: &UTrack, prev: &UPhoneme, next: &UPhoneme) -> bool {
        if !preferences::get().diff_singer_merge_nearby_phrases {
            return false;
        }
        let gap_ms = next.position_ms - prev.end_ms;
        let (_, tail_ms) = self.phrase_padding(track.singer_ref.as_ref(), &[prev]);
        let (head_ms, _) = self.phrase_padding(track.singer_ref.as_ref(), &[next]);
        gap_ms < head_ms + tail_ms
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let _render_lock = RENDER_LOCK.lock();
        let _dml_scope = onnx::enter_dml_scope();
        if context.cancellation.is_cancelled() {
            return Ok(RenderResult::default());
        }
        let mut result = self.layout(phrase)?;
        let singer = ds_singer(phrase)?;
        let (preferred_depth, steps) = {
            let prefs = preferences::get();
            (prefs.diff_singer_depth, prefs.diff_singer_steps)
        };
        let depth = render_depth(&singer.ds_config, preferred_depth)?;
        let wav_path = PathManager::inst().cache_path.join(wav_cache_name(phrase.hash, depth, steps));
        phrase.add_cache_file(&wav_path);
        let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
        let progress_info =
            format!("Track {}: {DIFFSINGER} depth={} steps={steps} \"{}\"", context.track_no + 1, format_f2(depth), phonemes.join(" "));
        if wav_path.is_file() {
            match format::open_file(&wav_path).and_then(|wave| format::get_mono_samples(&wave)) {
                Ok(samples) => result.samples = Some(samples),
                Err(e) => log::error!("Failed to read cached render, re-rendering. {e:#}"),
            }
        }
        if result.samples.is_none() {
            result.samples = self.invoke_diffsinger(phrase, depth, steps, context)?;
            if let Some(samples) = &result.samples {
                format::write_mono16_wav(&wav_path, samples)?;
            }
        }
        if result.samples.is_some() {
            renderers::apply_dynamics(phrase, &mut result);
        }
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        Ok(result)
    }

    /// Errors are logged: the trait has no error channel here.
    fn load_rendered_pitch(&self, phrase: &RenderPhrase) -> Option<RenderPitchResult> {
        self.load_rendered_pitch_with(phrase, None, false).map_err(|e| log::error!("Failed to load rendered pitch: {e:#}")).ok()
    }

    fn load_rendered_real_curves(&self, phrase: &RenderPhrase) -> Vec<RenderRealCurveResult> {
        self.try_load_rendered_real_curves(phrase).unwrap_or_else(|e| {
            log::error!("Failed to load rendered real curves: {e:#}");
            Vec::new()
        })
    }

    fn suggested_expressions(&self, singer: Option<&SingerRef>, _settings: &URenderSettings) -> Vec<UExpressionDescriptor> {
        let mut result = vec![
            UExpressionDescriptor::curve("velocity (curve)", VELC, 0.0, 200.0, 100.0),
            UExpressionDescriptor::curve("energy (curve)", ENE, -100.0, 100.0, 0.0),
            UExpressionDescriptor::curve("pitch expressiveness (curve)", PEXP, 0.0, 100.0, 100.0),
        ];
        let ds_singer = singer.and_then(|s| s.as_any().downcast_ref::<DiffSingerSinger>());
        if let Some(singer) = ds_singer.filter(|s| s.ds_config.speakers.is_some()) {
            for (index, subbank) in singer.subbank_list().iter().enumerate() {
                let curve_abbr = format!("{}{:02}", utils::VOICE_COLOR_HEADER, index + 1);
                result.push(UExpressionDescriptor::curve(&format!("voice color {}", subbank.color), &curve_abbr, 0.0, 100.0, 0.0));
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DsConfig;

    #[test]
    fn wav_cache_names_round_depth_midpoints_away_from_zero() {
        assert_eq!(wav_cache_name(0xab, 0.125, 20), "ds-00000000000000ab-depth0.13-steps20.wav");
        assert_eq!(wav_cache_name(u64::MAX, 1.0, 5), "ds-ffffffffffffffff-depth1.00-steps5.wav");
    }

    #[test]
    fn depth_is_capped_by_the_model_only_with_variable_depth() {
        let fixed = DsConfig::default();
        let variable = DsConfig { use_variable_depth_value: Some(true), max_depth_value: 600.0, ..DsConfig::default() };
        let unset = DsConfig { use_variable_depth_value: Some(true), max_depth_value: -1.0, ..DsConfig::default() };

        assert_eq!(render_depth(&fixed, 0.3).unwrap(), 1.0);
        assert_eq!(render_depth(&variable, 0.8).unwrap(), 0.6);
        assert_eq!(render_depth(&variable, 0.3).unwrap(), 0.3);
        assert!(render_depth(&unset, 0.3).is_err());
    }

    #[test]
    fn variable_depth_rounds_the_depth_to_a_multiple_of_the_speedup() {
        let config = DsConfig { use_variable_depth_value: Some(true), max_depth_value: 1000.0, ..DsConfig::default() };

        let inputs = acoustic_sampling_inputs(&config, 0.6, 7);

        assert_eq!(inputs, vec![NamedTensor::int64_scalar("depth", 595), NamedTensor::int64_scalar("speedup", 85)]);
    }

    #[test]
    fn fixed_depth_uses_a_speedup_dividing_1000() {
        assert_eq!(acoustic_sampling_inputs(&DsConfig::default(), 1.0, 20), vec![NamedTensor::int64_scalar("speedup", 50)]);
    }

    #[test]
    fn continuous_acceleration_passes_steps_and_a_float_depth() {
        let config = DsConfig { use_continuous_acceleration: true, use_variable_depth_value: Some(true), ..DsConfig::default() };

        let inputs = acoustic_sampling_inputs(&config, 0.4, 12);

        assert_eq!(inputs, vec![NamedTensor::float("depth", &[1], vec![0.4]), NamedTensor::int64_scalar("steps", 12)]);
    }

    #[test]
    fn mel_bases_convert_between_ten_and_e() {
        assert_eq!(mel_base_factor("e", "10").unwrap(), Some(2.30259));
        assert_eq!(mel_base_factor("10", "e").unwrap(), Some(0.434294));
        assert_eq!(mel_base_factor("e", "e").unwrap(), None);
    }

    #[test]
    fn mismatching_mel_specs_are_rejected() {
        let acoustic = DsConfig::default();
        let matching = DsVocoderConfig::default();
        let other_hop = DsVocoderConfig { hop_size: 256, ..DsVocoderConfig::default() };
        let too_many_bins = DsVocoderConfig { num_mel_bins: 256, ..DsVocoderConfig::default() };

        assert!(check_mel_specs(&acoustic, &matching).is_ok());
        assert_eq!(
            check_mel_specs(&acoustic, &other_hop).unwrap_err().to_string(),
            "Vocoder and acoustic model has mismatching hop size (256 != 512)"
        );
        assert_eq!(
            check_mel_specs(&acoustic, &too_many_bins).unwrap_err().to_string(),
            "Vocoder num_mel_bins must be between 1 and 255, but got 256"
        );
    }

    #[test]
    fn gender_scales_follow_the_key_shift_range() {
        assert_eq!(gender_scales(&[-5.0, 5.0]), (0.024, 0.024));
        assert_eq!(gender_scales(&[0.0, 4.0]), (0.03, 0.0));
    }

    #[test]
    fn only_variance_curves_refresh_real_curves() {
        assert!(should_refresh_real_curves_on_curve_edit("ene"));
        assert!(should_refresh_real_curves_on_curve_edit("brec"));
        assert!(should_refresh_real_curves_on_curve_edit("voic"));
        assert!(should_refresh_real_curves_on_curve_edit("tenc"));
        assert!(!should_refresh_real_curves_on_curve_edit("dyn"));
        assert!(!should_refresh_real_curves_on_curve_edit("pexp"));
    }

    #[test]
    fn voice_color_and_listed_expressions_are_supported() {
        let renderer = DiffSingerRenderer::new();

        assert!(renderer.supports_expression(&UExpressionDescriptor::curve("", "cl03", 0.0, 100.0, 0.0)));
        assert!(renderer.supports_expression(&UExpressionDescriptor::curve("", "velc", 0.0, 200.0, 100.0)));
        assert!(!renderer.supports_expression(&UExpressionDescriptor::curve("", "clx", 0.0, 100.0, 0.0)));
        assert!(!renderer.supports_expression(&UExpressionDescriptor::curve("", "vel", 0.0, 100.0, 0.0)));
    }
}
