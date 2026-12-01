//! `VogenRenderer`: the bundled f0 model and the singer's acoustic model, synthesized by WORLD.

use std::path::PathBuf;

use openutau_audio::format::{get_mono_samples, open_file, write_mono16_wav};
use openutau_core::ustx::{abbr, UExpressionDescriptor, USingerType};
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;
use openutau_ml::onnx::{self, OnnxRunnerChoice};
use openutau_render::renderers::{apply_dynamics, VOGEN};
use openutau_render::{RenderContext, RenderPhrase, RenderPitchResult, RenderResult, Renderer};
use openutau_worldline::{decode_bap_to_ap, decode_mgc_to_sp, world_synthesize, Aperiodicity, Controls, Spectrum};
use ort::value::Tensor;
use parking_lot::Mutex;

use crate::data;
use crate::npy;
use crate::singer::VogenSinger;

const FS: i32 = 44100;
const FFT_SIZE: usize = 2048;
const HEAD_MS: f32 = 500.0;
const TAIL_MS: f32 = 500.0;
const FRAME_MS: f32 = 10.0;
const PITCH_INTERVAL: i32 = 5;

const SUPPORTED_EXPRESSIONS: [&str; 7] = [abbr::DYN, abbr::PITD, abbr::GENC, abbr::BREC, abbr::SHFC, abbr::TENC, abbr::VOIC];

static RENDER_LOCK: Mutex<()> = Mutex::new(());

pub struct VogenRenderer;

fn wav_path(phrase: &RenderPhrase) -> PathBuf {
    PathManager::inst().cache_path.join(format!("vog-{:016x}.wav", phrase.hash))
}

fn f0_path(phrase: &RenderPhrase) -> PathBuf {
    PathManager::inst().cache_path.join(format!("vog-{:016x}-f0.npy", phrase.hash))
}

/// The curve index of synthesis frame `i`, counted after the head frames.
fn curve_index(phrase: &RenderPhrase, i: usize) -> usize {
    let pos_ms = phrase.position_ms - phrase.leading_ms + (i as f32 * FRAME_MS) as f64;
    let ticks = phrase.time_axis.ms_pos_to_tick_pos(pos_ms) - (phrase.position - phrase.leading);
    ((ticks as f64 / PITCH_INTERVAL as f64) as i32).max(0) as usize
}

/// Curve values on the synthesis frames; the head and tail frames take the default.
fn sample_curve(
    phrase: &RenderPhrase,
    curve: Option<&[f32]>,
    default_value: f64,
    length: usize,
    head_frames: usize,
    tail_frames: usize,
    convert: impl Fn(f64) -> f64,
) -> Vec<f64> {
    let Some(curve) = curve else {
        return vec![default_value; length];
    };
    let mut result = vec![0.0; length];
    for i in 0..length.saturating_sub(head_frames + tail_frames) {
        if let Some(&value) = curve.get(curve_index(phrase, i)) {
            result[i + head_frames] = convert(value as f64);
        }
    }
    result[..head_frames.min(length)].fill(default_value);
    result[length.saturating_sub(tail_frames)..].fill(default_value);
    result
}

fn frames_of(duration_ms: f64) -> i64 {
    (duration_ms / FRAME_MS as f64).round_ties_even() as i64
}

fn string_tensor(shape: Vec<usize>, values: &[String]) -> anyhow::Result<ort::value::DynValue> {
    Ok(Tensor::from_string_array((shape, values))?.into_dyn())
}

impl VogenRenderer {
    fn invoke_vogen(&self, phrase: &RenderPhrase) -> anyhow::Result<Vec<f32>> {
        let singer = phrase
            .singer
            .as_ref()
            .and_then(|s| s.as_any().downcast_ref::<VogenSinger>())
            .ok_or_else(|| anyhow::anyhow!("Object reference not set to an instance of an object."))?;
        let head_frames = (HEAD_MS / FRAME_MS) as usize;
        let tail_frames = (TAIL_MS / FRAME_MS) as usize;

        let note_pitches: Vec<f32> = std::iter::once(0.0).chain(phrase.notes.iter().map(|n| n.tone as f32)).chain([0.0]).collect();
        let mut note_durs: Vec<i64> =
            std::iter::once(head_frames as i64).chain(phrase.notes.iter().map(|n| frames_of(n.duration_ms))).chain([tail_frames as i64]).collect();
        let note_to_char_index: Vec<i64> = (0..note_durs.len() as i64).collect();
        let phonemes: Vec<String> = std::iter::once(String::new()).chain(phrase.phones.iter().map(|p| p.phoneme.clone())).chain([String::new()]).collect();
        let ph_durs: Vec<i64> =
            std::iter::once(head_frames as i64).chain(phrase.phones.iter().map(|p| frames_of(p.duration_ms))).chain([tail_frames as i64]).collect();
        let total_frames = ph_durs.iter().sum::<i64>().max(0) as usize;

        let to_freq = |x: f64| music_math::tone_to_freq(x * 0.01);
        let mut f0 = sample_curve(phrase, Some(phrase.pitches.as_slice()), 0.0, total_frames, head_frames, tail_frames, to_freq);
        let mut f0_shifted: Vec<f32> = f0.iter().map(|&f| f as f32).collect();
        if let Some(tone_shift) = &phrase.tone_shift {
            for i in 0..f0.len().saturating_sub(head_frames + tail_frames) {
                let index = curve_index(phrase, i);
                if index < phrase.pitches.len() {
                    let shift = *tone_shift.get(index).ok_or_else(|| anyhow::anyhow!("Index was outside the bounds of the array."))?;
                    f0_shifted[i + head_frames] = to_freq((phrase.pitches[index] + shift) as f64) as f32;
                }
            }
        }
        note_durs[0] += ph_durs.iter().sum::<i64>() - note_durs.iter().sum::<i64>();
        let bre_amp = vec![0f32; f0.len()];

        let f0_session = onnx::session_from_memory(data::F0_MAN, OnnxRunnerChoice::Cpu)?;
        let f0_out = run_f0_model(f0_session, &note_pitches, &note_durs, &note_to_char_index, &phonemes, &ph_durs)?;
        anyhow::ensure!(f0_out.len() >= f0.len(), "Index was outside the bounds of the array.");
        let f0_array = f0_out[..f0.len()].to_vec();
        for (value, &predicted) in f0.iter_mut().zip(&f0_array) {
            if predicted < f32::EPSILON {
                *value = 0.0;
            }
        }
        npy::save_f32(&f0_path(phrase), &f0_array)?;

        let mut session = onnx::session_from_memory(&singer.model, OnnxRunnerChoice::Cpu)?;
        let inputs = vec![
            ("phs", string_tensor(vec![1, phonemes.len()], &phonemes)?),
            ("phDurs", onnx::tensor(&[1, phonemes.len()], ph_durs.clone())?),
            ("f0", onnx::tensor(&[1, f0.len()], f0_shifted)?),
            ("breAmp", onnx::tensor(&[1, f0.len()], bre_amp)?),
        ];
        let (mgc, bap) = {
            let _dml_scope = onnx::enter_dml_scope();
            let outputs = session.run(inputs)?;
            let to_f64 = |value: &ort::value::DynValue| -> anyhow::Result<Vec<f64>> { Ok(onnx::extract::<f32>(value)?.into_iter().map(f64::from).collect()) };
            (to_f64(&outputs[0])?, to_f64(&outputs[outputs.len() - 1])?)
        };
        let sp = decode_mgc_to_sp(f0.len(), &mgc, FFT_SIZE, FS);
        let ap = decode_bap_to_ap(f0.len(), &bap, FFT_SIZE, FS);

        let around_half = |x: f64| 0.5 + 0.005 * x;
        let gender = sample_curve(phrase, phrase.gender.as_deref().map(Vec::as_slice), 0.5, total_frames, head_frames, tail_frames, around_half);
        let tension = sample_curve(phrase, phrase.tension.as_deref().map(Vec::as_slice), 0.5, total_frames, head_frames, tail_frames, around_half);
        let breathiness =
            sample_curve(phrase, phrase.breathiness.as_deref().map(Vec::as_slice), 0.5, total_frames, head_frames, tail_frames, around_half);
        let voicing = sample_curve(phrase, phrase.voicing.as_deref().map(Vec::as_slice), 1.0, total_frames, head_frames, tail_frames, |x| 0.01 * x);
        let controls = Controls { gender: Some(&gender), tension: Some(&tension), breathiness: Some(&breathiness), voicing: Some(&voicing) };
        let samples = world_synthesize(&f0, Spectrum::Sp(&sp), Aperiodicity::Ap(&ap), FFT_SIZE, FRAME_MS as f64, FS, &controls);
        Ok(samples.into_iter().map(|s| s as f32).collect())
    }
}

fn run_f0_model(
    mut session: ort::session::Session,
    note_pitches: &[f32],
    note_durs: &[i64],
    note_to_char_index: &[i64],
    phonemes: &[String],
    ph_durs: &[i64],
) -> anyhow::Result<Vec<f32>> {
    let inputs = vec![
        ("notePitches", onnx::tensor(&[note_pitches.len()], note_pitches.to_vec())?),
        ("noteDurs", onnx::tensor(&[note_durs.len()], note_durs.to_vec())?),
        ("noteToCharIndex", onnx::tensor(&[note_to_char_index.len()], note_to_char_index.to_vec())?),
        ("phs", string_tensor(vec![phonemes.len()], phonemes)?),
        ("phDurs", onnx::tensor(&[phonemes.len()], ph_durs.to_vec())?),
    ];
    let _dml_scope = onnx::enter_dml_scope();
    let outputs = session.run(inputs)?;
    onnx::extract::<f32>(&outputs[0])
}

impl Renderer for VogenRenderer {
    fn name(&self) -> &str {
        VOGEN
    }

    fn singer_type(&self) -> USingerType {
        USingerType::Vogen
    }

    fn supports_render_pitch(&self) -> bool {
        true
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        SUPPORTED_EXPRESSIONS.contains(&descriptor.abbr.as_str())
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        Ok(RenderResult {
            samples: None,
            leading_ms: HEAD_MS as f64,
            position_ms: phrase.position_ms,
            estimated_length_ms: HEAD_MS as f64 + phrase.duration_ms + TAIL_MS as f64,
        })
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let _guard = RENDER_LOCK.lock();
        if context.cancellation.is_cancelled() {
            return Ok(RenderResult::default());
        }
        let mut result = self.layout(phrase)?;
        let wav_path = wav_path(phrase);
        phrase.add_cache_file(&wav_path);
        let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
        let progress_info = format!("Track {}: {VOGEN} \"{}\"", context.track_no + 1, phonemes.join(" "));
        context.progress.complete(0, &progress_info);
        if wav_path.is_file() {
            match open_file(&wav_path).and_then(|file| get_mono_samples(&file)) {
                Ok(samples) => result.samples = Some(samples),
                Err(e) => log::error!("Failed to render. {e:#}"),
            }
        }
        if result.samples.is_none() {
            let samples = self.invoke_vogen(phrase)?;
            write_mono16_wav(&wav_path, &samples)?;
            result.samples = Some(samples);
        }
        apply_dynamics(phrase, &mut result);
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        Ok(result)
    }

    fn load_rendered_pitch(&self, phrase: &RenderPhrase) -> Option<RenderPitchResult> {
        let path = f0_path(phrase);
        if !path.is_file() {
            return None;
        }
        let f0 = match npy::load_f32(&path) {
            Ok(f0) => f0,
            Err(e) => {
                log::error!("Failed to load {}: {e:#}", path.display());
                return None;
            }
        };
        let tones: Vec<f32> = f0.iter().map(|&f| music_math::freq_to_tone(f as f64) as f32).collect();
        let layout = self.layout(phrase).ok()?;
        let mut t = layout.position_ms - layout.leading_ms;
        let ticks = tones
            .iter()
            .map(|_| {
                t += FRAME_MS as f64;
                (phrase.time_axis.ms_pos_to_tick_pos(t) - phrase.position) as f32
            })
            .collect();
        Some(RenderPitchResult { ticks, tones, retake_mask: None, voiced: None })
    }
}
