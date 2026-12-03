//! `VoicevoxRenderer`: phrases synthesized by the VOICEVOX engine.

use std::path::Path;

use openutau_audio::format::{get_mono_samples, open_file};
use openutau_core::ustx::{abbr, Singer, SingerRef, UExpressionDescriptor, URenderSettings, USingerType};
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;
use openutau_render::renderer::MessageCustomizableError;
use openutau_render::renderers::{apply_dynamics, VOICEVOX};
use openutau_render::{RenderContext, RenderPhrase, RenderPitchResult, RenderResult, Renderer};
use parking_lot::Mutex;

use crate::client::{VoicevoxClient, VoicevoxError, VoicevoxUrl};
use crate::f0_smoother::F0Smoother;
use crate::singer::VoicevoxSinger;
use crate::utils::{self, Phonemes, VoicevoxNote, VoicevoxSynthParams, FPS, HEAD_S, MIN_FRAMES, REPM, SMOC, TAIL_S, VOLC};

const SUPPORTED_EXPRESSIONS: [&str; 9] = [abbr::DYN, abbr::PITD, abbr::CLR, abbr::VOL, abbr::DIR, abbr::SHFT, VOLC, SMOC, REPM];

/// The engine synthesizes one phrase at a time.
static RENDER_LOCK: Mutex<()> = Mutex::new(());

const FRAME_MS: f64 = 1000.0 / FPS;

pub struct VoicevoxRenderer;

fn voicevox_singer(phrase: &RenderPhrase) -> Option<&VoicevoxSinger> {
    phrase.singer.as_ref()?.as_any().downcast_ref::<VoicevoxSinger>()
}

fn pau_frames(seconds: i32) -> i32 {
    (seconds as f64 * FPS).round() as i32
}

fn total_frames(phonemes: &[Phonemes]) -> usize {
    phonemes.iter().map(|p| p.frame_length).sum::<i32>().max(0) as usize
}

fn head_and_tail_frames(phonemes: &[Phonemes]) -> anyhow::Result<(usize, usize)> {
    let (Some(head), Some(tail)) = (phonemes.first(), phonemes.last()) else {
        anyhow::bail!("Index was out of range.");
    };
    Ok((head.frame_length.max(0) as usize, tail.frame_length.max(0) as usize))
}

fn tone_shift_ratio(phrase: &RenderPhrase) -> f64 {
    2f64.powf((-phrase.phones[0].tone_shift) as f64 / 12.0)
}

impl VoicevoxRenderer {
    /// Updates the phonemes of the engine's frame query from the phrase, and its f0 and volume
    /// from the score.
    fn phrase_to_synth_params(&self, phrase: &RenderPhrase, singer: &VoicevoxSinger, pitch_slur: bool) -> anyhow::Result<VoicevoxSynthParams> {
        let config = singer.voicevox_config();
        let base_singer_id = utils::base_singer_id(config.as_ref());
        utils::initialized_speaker(&base_singer_id, true)?;
        let v_notes = build_v_notes(phrase)?;

        let vq_main = utils::note_groups_to_vquery(&v_notes, false);
        let mut vs_params;
        if utils::is_phoneme_note_count_match(phrase) {
            vs_params = utils::voice_base(&vq_main, &base_singer_id)?;
        } else {
            let vs_params_server = utils::voice_base(&vq_main, &base_singer_id)?;
            vs_params = phoneme_to_synth_params(phrase);
            let vs_params_user = vs_params.clone();
            if vs_params.phonemes.len() == vs_params_server.phonemes.len() {
                for (phoneme, server) in vs_params.phonemes.iter_mut().zip(&vs_params_server.phonemes) {
                    phoneme.phoneme = server.phoneme.clone();
                }
            }
            vs_params.f0 = utils::query_to_f0(&vq_main, &vs_params, &base_singer_id)?;
            vs_params.volume = utils::query_to_volume(&vq_main, &vs_params, &base_singer_id)?;
            for (phoneme, user) in vs_params.phonemes.iter_mut().zip(&vs_params_user.phonemes) {
                phoneme.phoneme = user.phoneme.clone();
            }
        }
        if pitch_slur {
            utils::adjust_f0_for_slur(&utils::note_groups_to_vquery(&v_notes, true), &mut vs_params.f0);
        }
        Ok(vs_params)
    }

    /// The wav bytes the engine returns for the phrase.
    fn synthesize(&self, phrase: &RenderPhrase, singer: &VoicevoxSinger) -> anyhow::Result<Vec<u8>> {
        let mut vs_params = self.phrase_to_synth_params(phrase, singer, false)?;
        let frames = total_frames(&vs_params.phonemes);
        let (head_frames, tail_frames) = head_and_tail_frames(&vs_params.phonemes)?;
        if phrase.phones[0].direct {
            let ratio = tone_shift_ratio(phrase);
            vs_params.f0.iter_mut().for_each(|f0| *f0 *= ratio);
        } else {
            let to_freq = |x: f64| music_math::tone_to_freq(x * 0.01);
            vs_params.f0 = utils::sample_curve(phrase, Some(phrase.pitches.as_slice()), 0.0, FRAME_MS, frames, head_frames, tail_frames, 0.0, to_freq);
        }

        match phrase.curves.iter().find(|(abbr, _)| abbr == VOLC) {
            Some((_, curve)) => {
                let volumes = utils::sample_curve(phrase, Some(curve.as_slice()), 0.0, FRAME_MS, frames, head_frames, tail_frames, -10.0, |x| x * 0.01);
                anyhow::ensure!(vs_params.volume.len() <= volumes.len(), "Index was outside the bounds of the array.");
                vs_params.volume.iter_mut().zip(&volumes).for_each(|(volume, scale)| *volume *= scale);
            }
            None => {
                let volume = phrase.phones[0].volume as f64;
                vs_params.volume.iter_mut().for_each(|v| *v *= volume);
            }
        }
        let volume_count = vs_params.volume.len();
        anyhow::ensure!(head_frames <= volume_count && tail_frames <= volume_count, "Index was out of range.");
        vs_params.volume[..head_frames].fill(0.0);
        vs_params.volume[volume_count - tail_frames..].fill(0.0);

        let speaker_id = speaker_id(phrase, singer)?;
        utils::initialized_speaker(&speaker_id.to_string(), false)?;
        let url = VoicevoxUrl {
            accept: "audio/wav".into(),
            ..VoicevoxUrl::new("POST", "/frame_synthesis").query("speaker", speaker_id.to_string()).body(serde_json::to_string(&vs_params)?)
        };
        let (_, bytes) = VoicevoxClient::inst().send_request(&url)?;
        Ok(bytes)
    }

    fn render_pitch(&self, phrase: &RenderPhrase, singer: &VoicevoxSinger) -> anyhow::Result<RenderPitchResult> {
        let vs_params = self.phrase_to_synth_params(phrase, singer, true)?;
        let frames = total_frames(&vs_params.phonemes);
        let ratio = tone_shift_ratio(phrase);
        let mut f0: Vec<f64> = vs_params.f0.iter().map(|f0| f0 * ratio).collect();

        if let Some((_, curve)) = phrase.curves.iter().find(|(abbr, _)| abbr == SMOC) {
            let (head_frames, tail_frames) = head_and_tail_frames(&vs_params.phonemes)?;
            let offset = -(HEAD_S as f64 + 10.0);
            let widths = utils::sample_curve(phrase, Some(curve.as_slice()), 0.0, FRAME_MS, frames, head_frames, tail_frames, offset, |x| x);
            let mut smoother = F0Smoother::new(&f0);
            smoother.smoothen_width_list = widths.iter().map(|&w| w as i32).collect();
            f0 = smoother.get_smoothened_f0_list(&f0)?;
        }

        let layout = self.layout(phrase)?;
        let mut t = layout.position_ms - layout.leading_ms;
        let mut ticks = vec![0.0; frames];
        let tones: Vec<f32> = f0.iter().map(|&value| music_math::freq_to_tone(value) as f32).collect();
        for tick in ticks.iter_mut().take(tones.len()) {
            t += FRAME_MS;
            *tick = (phrase.time_axis.ms_pos_to_tick_pos(t) - phrase.position) as f32;
        }
        anyhow::ensure!(tones.len() <= frames, "Index was outside the bounds of the array.");
        let frame_lengths: Vec<i32> = vs_params.phonemes.iter().map(|p| p.frame_length).collect();
        // The pau padding around the phrase is silence; unmasked, its pitch would be written past
        // the phrase end, over the next phrase.
        Ok(RenderPitchResult { tones, ticks, retake_mask: None, voiced: Some(padding_voiced_mask(&frame_lengths)) })
    }
}

/// The style of the phrase's voice color, else of the singer's first style, else 0.
fn speaker_id(phrase: &RenderPhrase, singer: &VoicevoxSinger) -> anyhow::Result<i32> {
    let config = singer.voicevox_config().unwrap_or_default();
    let first_suffix = singer.subbanks().get(1).map(|s| s.suffix.clone()).ok_or_else(|| anyhow::anyhow!("Index was out of range."))?;
    let phone_suffix = &phrase.phones[0].suffix;
    let mut id = 0;
    for style in &config.styles {
        let is_frame_decode = style.kind == "frame_decode";
        if style.name == first_suffix && is_frame_decode {
            id = style.id;
        }
        if style.name == *phone_suffix && is_frame_decode {
            id = style.id;
        } else if format!("{}_{}", style.name, style.kind) == *phone_suffix {
            id = style.id;
        }
    }
    Ok(id)
}

fn build_v_notes(phrase: &RenderPhrase) -> anyhow::Result<Vec<VoicevoxNote>> {
    let Some(first_phone) = phrase.phones.first() else {
        let message = "Failed to create a voice base. One or more phonemes may not be supported by the VOICEVOX engine.\n";
        let detail = "An error occurred while creating a voice base from the current phrase. This may be caused by unsupported phonemes, invalid input, or a mismatch between phonemes and hiragana.\nPhonemes: \nDetails: Index was outside the bounds of the array.";
        return Err(MessageCustomizableError::new(message, detail, None).into());
    };
    Ok(phrase
        .notes
        .iter()
        .map(|note| VoicevoxNote {
            lyric: utils::engine_lyric(&note.lyric),
            position_ms: note.position_ms,
            duration_ms: note.duration_ms,
            tone: note.tone + first_phone.tone_shift,
        })
        .collect())
}

/// The frame query of the phrase's own phonemes, between a head and a tail pau, with f0 and
/// volume zeroed.
fn phoneme_to_synth_params(phrase: &RenderPhrase) -> VoicevoxSynthParams {
    let mut phonemes = vec![Phonemes { phoneme: "pau".into(), frame_length: pau_frames(HEAD_S) }];
    let mut cursor = if phrase.phones.is_empty() { 0 } else { utils::to_frame(utils::get_synth_span(phrase).0) };
    for phone in &phrase.phones {
        let end_ms = phone.position_ms + phone.duration_ms;
        let end_frame = utils::to_end_frame(cursor, end_ms, utils::is_plosive(&phone.phoneme), MIN_FRAMES);
        phonemes.push(Phonemes { phoneme: phone.phoneme.clone(), frame_length: end_frame - cursor });
        cursor = end_frame;
    }
    phonemes.push(Phonemes { phoneme: "pau".into(), frame_length: pau_frames(TAIL_S) });
    let frames = total_frames(&phonemes);
    VoicevoxSynthParams { f0: vec![0.0; frames], volume: vec![0.0; frames], phonemes, ..Default::default() }
}

/// Per-frame voiced flags for phonemes padded by a pau at both ends: unvoiced over the first and
/// the last phoneme.
pub fn padding_voiced_mask(phoneme_frame_lengths: &[i32]) -> Vec<bool> {
    let last = phoneme_frame_lengths.len().saturating_sub(1);
    phoneme_frame_lengths
        .iter()
        .enumerate()
        .flat_map(|(i, &length)| {
            let padding = i == 0 || i == last;
            std::iter::repeat(!padding).take(length.max(0) as usize)
        })
        .collect()
}

/// `phrase.hash` does not cover SHFT, so the cache name mixes it in here, with what else picks
/// the voice.
fn hash_phrase_groups(phrase: &RenderPhrase) -> u64 {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&phrase.pre_effect_hash.to_le_bytes());
    bytes.extend_from_slice(&phrase.phones[0].tone.to_le_bytes());
    bytes.push(phrase.phones[0].direct as u8);
    bytes.extend_from_slice(&phrase.phones[0].tone_shift.to_le_bytes());
    for phone in &phrase.phones {
        bytes.extend_from_slice(&phone.tone.to_le_bytes());
    }
    bytes.extend_from_slice(&phrase.phones[0].volume.to_le_bytes());
    xxhash_rust::xxh64::xxh64(&bytes, 0)
}

/// C# rethrows user-facing errors, turns engine errors into one and only logs the rest.
fn synthesis_failure(error: anyhow::Error) -> Option<anyhow::Error> {
    if error.downcast_ref::<MessageCustomizableError>().is_some() {
        return Some(error);
    }
    if let Some(voicevox) = error.downcast_ref::<VoicevoxError>() {
        let message = voicevox.message.clone();
        return Some(MessageCustomizableError::new("Failed to create the audio.", message, Some(format!("{error:#}"))).into());
    }
    log::error!("Failed to create the audio. {error:#}");
    None
}

impl Renderer for VoicevoxRenderer {
    fn name(&self) -> &str {
        VOICEVOX
    }

    fn singer_type(&self) -> USingerType {
        USingerType::Voicevox
    }

    fn supports_render_pitch(&self) -> bool {
        true
    }

    fn supports_phoneme_envelope(&self) -> bool {
        false
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        SUPPORTED_EXPRESSIONS.contains(&descriptor.abbr.as_str())
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        let (start_ms, end_ms) = utils::get_synth_span(phrase);
        Ok(utils::compute_layout(start_ms, end_ms, phrase.leading_ms))
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let _guard = RENDER_LOCK.lock();
        let Some(singer) = voicevox_singer(phrase).filter(|s| s.voicevox_config().is_some()) else {
            return Ok(RenderResult::default());
        };
        if context.cancellation.is_cancelled() {
            return Ok(RenderResult::default());
        }
        let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
        let progress_info = format!("Track {}: {VOICEVOX} \"{}\"", context.track_no + 1, phonemes.join(" "));
        context.progress.complete(0, &progress_info);
        let tone_hash = hash_phrase_groups(phrase);
        let wav_path = PathManager::inst().cache_path.join(format!("vv-{:016x}_{tone_hash:016x}.wav", phrase.hash));
        phrase.add_cache_file(&wav_path);
        let mut result = self.layout(phrase)?;
        if !wav_path.is_file() {
            let written = self.synthesize(phrase, singer).and_then(|bytes| Ok(std::fs::write(&wav_path, bytes)?));
            if let Some(failure) = written.err().and_then(synthesis_failure) {
                return Err(failure);
            }
            if context.cancellation.is_cancelled() {
                return Ok(RenderResult::default());
            }
        }
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        if wav_path.is_file() {
            result.samples = Some(get_mono_samples(&open_file(Path::new(&wav_path))?)?);
            apply_dynamics(phrase, &mut result);
        }
        Ok(result)
    }

    /// C# throws "Failed to create pitch data."; the trait has no error, so it is logged.
    fn load_rendered_pitch(&self, phrase: &RenderPhrase) -> Option<RenderPitchResult> {
        let singer = voicevox_singer(phrase)?;
        match self.render_pitch(phrase, singer) {
            Ok(result) => Some(result),
            Err(e) => {
                log::error!("Failed to create pitch data. {e:#}");
                None
            }
        }
    }

    fn suggested_expressions(&self, _singer: Option<&SingerRef>, _settings: &URenderSettings) -> Vec<UExpressionDescriptor> {
        vec![
            UExpressionDescriptor::curve("input volume (curve)", VOLC, 0.0, 200.0, 100.0),
            UExpressionDescriptor::curve("pitch smoothened (curve)", SMOC, 0.0, 10.0, 0.0),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_voiced_mask_marks_only_padding_as_unvoiced() {
        let mask = padding_voiced_mask(&[2, 1, 3, 2]);

        assert_eq!(mask, vec![false, false, true, true, true, true, false, false]);
    }

    #[test]
    fn padding_voiced_mask_phrase_without_phonemes_is_all_unvoiced() {
        assert_eq!(padding_voiced_mask(&[2, 2]), vec![false; 4]);
    }

    #[test]
    fn padding_voiced_mask_empty_list_returns_empty_mask() {
        assert!(padding_voiced_mask(&[]).is_empty());
    }

    #[test]
    fn padding_voiced_mask_length_matches_total_frames() {
        let mask = padding_voiced_mask(&[86, 4, 12, 7, 86]);

        assert_eq!(mask.len(), 4 + 12 + 7 + 86 + 86);
        assert_eq!(mask.iter().filter(|&&voiced| voiced).count(), 23);
    }

    #[test]
    fn engine_errors_become_user_facing_and_others_are_only_logged() {
        let engine = synthesis_failure(VoicevoxError::new("VOICEVOX engine is not reachable.").into()).unwrap();
        let other = synthesis_failure(anyhow::anyhow!("Index was out of range."));

        let failure = engine.downcast_ref::<MessageCustomizableError>().unwrap();
        assert_eq!(failure.message, "Failed to create the audio.");
        assert_eq!(failure.translatable_message, "VOICEVOX engine is not reachable.");
        assert!(other.is_none());
    }

    #[test]
    fn suggested_expressions_are_volume_and_smoothing_curves() {
        let expressions = VoicevoxRenderer.suggested_expressions(None, &URenderSettings::default());

        let abbrs: Vec<(&str, f32, f32, f32)> = expressions.iter().map(|e| (e.abbr.as_str(), e.min, e.max, e.default_value)).collect();
        assert_eq!(abbrs, vec![("volc", 0.0, 200.0, 100.0), ("smoc", 0.0, 10.0, 0.0)]);
    }
}
