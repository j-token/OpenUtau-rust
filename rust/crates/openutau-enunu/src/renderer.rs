//! `EnunuRenderer`: the ENUNU server turns a phrase's UST into acoustic features; the wav comes
//! from the server's vocoder (synthe) or from WORLD in OpenUtau.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_audio::format::{correct_sample_scale, get_mono_samples, get_samples, open_file, write_mono16_wav};
use openutau_audio::sample_provider::VecSampleProvider;
use openutau_core::ustx::{abbr, SingerRef, UExpressionDescriptor, UPhoneme, UProject, URenderSettings, USingerType, UTrack};
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;
use openutau_render::phrase::RenderPhone;
use openutau_render::renderers::{apply_dynamics, ENUNU};
use openutau_render::{RenderContext, RenderPhrase, RenderPitchResult, RenderResult, Renderer};
use openutau_worldline::{world_synthesize, Aperiodicity, Controls, Spectrum};
use parking_lot::Mutex;
use regex::Regex;

use crate::config::EnunuConfig;
use crate::connection::{EnunuConnection, EnunuServerFeatures};
use crate::npy;
use crate::singer::EnunuSinger;
use crate::utils::{write_ust, EnunuNote, HashWriter};

pub const HEAD_TICKS: i32 = 240;
pub const TAIL_TICKS: i32 = 240;
/// Rests shorter than this (half a beat) do not split phrases (see `should_merge_phrases`).
const MERGE_GAP_TICKS: i32 = 240;
const PITCH_INTERVAL: i32 = 5;

const SUPPORTED_EXPRESSIONS: [&str; 9] =
    [abbr::DYN, abbr::CLR, abbr::PITD, abbr::GENC, abbr::BREC, abbr::TENC, abbr::VOIC, abbr::VEL, abbr::SHFT];

/// Serializes `render` and `load_rendered_pitch`: both write the phrase's UST and read its work folder.
static RENDER_LOCK: Mutex<()> = Mutex::new(());

static FORMAT_ITEM: Lazy<Regex> = Lazy::new(|| Regex::new(r"\{[^}]*\}").unwrap());

/// Files of one phrase. The UST and the server's work folder are named from the phrase content
/// without pitch, so pitch edits reuse them; the wav also depends on pitch.
struct EnunuPaths {
    tmp_path: PathBuf,
    wav_path: PathBuf,
    voicebank_name_hash: String,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

impl EnunuPaths {
    fn ust_path(&self) -> PathBuf {
        with_suffix(&self.tmp_path, ".tmp")
    }
    fn enutmp_path(&self) -> PathBuf {
        with_suffix(&self.tmp_path, "_enutemp")
    }
    fn f0_path(&self) -> PathBuf {
        self.enutmp_path().join("f0.npy")
    }
    fn editor_f0_path(&self) -> PathBuf {
        self.enutmp_path().join("editorf0.npy")
    }
    fn mel_path(&self) -> PathBuf {
        self.enutmp_path().join("mel.npy")
    }
    fn vuv_path(&self) -> PathBuf {
        self.enutmp_path().join("vuv.npy")
    }
    fn sp_path(&self) -> PathBuf {
        self.enutmp_path().join("spectrogram.npy")
    }
    fn ap_path(&self) -> PathBuf {
        self.enutmp_path().join("aperiodicity.npy")
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn enunu_singer(phrase: &RenderPhrase) -> anyhow::Result<&EnunuSinger> {
    phrase
        .singer
        .as_ref()
        .and_then(|s| s.as_any().downcast_ref::<EnunuSinger>())
        .ok_or_else(|| anyhow::anyhow!("Object reference not set to an instance of an object."))
}

fn singer_config(phrase: &RenderPhrase) -> anyhow::Result<EnunuConfig> {
    let singer = phrase.singer.as_ref().ok_or_else(|| anyhow::anyhow!("Object reference not set to an instance of an object."))?;
    EnunuConfig::load(Path::new(&singer.location()))
}

fn hash_phrase_groups(phrase: &RenderPhrase) -> u64 {
    let mut writer = HashWriter::default();
    writer.u64(phrase.pre_effect_hash);
    for phone in &phrase.phones {
        // The phone hash has no position: without it, merged phrases that differ only in the
        // length of a rest would share the UST.
        writer.i32(phone.position);
        writer.i32(phone.tone_shift);
        writer.f32(phone.velocity);
    }
    writer.digest()
}

fn prepare_paths(phrase: &RenderPhrase) -> anyhow::Result<EnunuPaths> {
    let hash = hash_phrase_groups(phrase);
    let cache_path = &PathManager::inst().cache_path;
    let wav_hash = phrase.hash.wrapping_add(hash);
    Ok(EnunuPaths {
        tmp_path: cache_path.join(format!("enu-{hash:016x}")),
        wav_path: cache_path.join(format!("enu-{wav_hash:016x}.wav")),
        voicebank_name_hash: format!("{:016x}", enunu_singer(phrase)?.voicebank_name_hash()),
    })
}

/// .NET `String.Format` for the numbered items of a style format.
fn format_items(format: &str, values: &[String]) -> String {
    FORMAT_ITEM
        .replace_all(format, |captures: &regex::Captures| {
            let item = &captures[0][1..captures[0].len() - 1];
            let index: Option<usize> = item.split([',', ':']).next().and_then(|i| i.trim().parse().ok());
            index.and_then(|i| values.get(i)).cloned().unwrap_or_else(|| captures[0].to_string())
        })
        .into_owned()
}

/// The UST flags of a phoneme's style expressions, `key:values` per configured style format.
fn style_timbre(phone: &RenderPhone, config: &EnunuConfig) -> String {
    let mut timbre = if phone.suffix.is_empty() { String::new() } else { format!("{}/", phone.suffix) };
    for (key, style_format) in &config.extensions.style_format {
        let mut values = Vec::new();
        let mut part = format!("{key}:");
        let mut has_match = false;
        let expected = FORMAT_ITEM.find_iter(&style_format.format).count() + 1;
        for style_name in &style_format.index {
            let style_abbr = style_name.to_lowercase();
            let matching = phone.flags.iter().find(|(flag, _, flag_abbr)| {
                let name_parts: Vec<&str> = flag.split('/').collect();
                name_parts.len() > 1 && name_parts[0] == key && *flag_abbr == style_abbr
            });
            if let Some((_, value, _)) = matching {
                has_match = true;
                values.push(value.map(|v| v.to_string()).unwrap_or_default());
            }
        }
        if expected > 2 && values.len() == expected - 1 {
            part.push_str(&format_items(&style_format.format, &values));
        } else {
            log::warn!("Invalid format for {key}: {}", style_format.format);
        }
        if has_match {
            timbre.push_str(&part);
            timbre.push('/');
        }
    }
    timbre.trim_end_matches('/').to_string()
}

/// Head rest, one note per phoneme with the rests of a merged phrase between them, tail rest.
fn phrase_to_enunu_notes(phones: &[Arc<RenderPhone>], config: &EnunuConfig) -> Vec<EnunuNote> {
    let mut notes = vec![EnunuNote { lyric: "R".into(), length: HEAD_TICKS, note_num: phones[0].tone, ..Default::default() }];
    for (p, phone) in phones.iter().enumerate() {
        if p > 0 && phone.position > phones[p - 1].end {
            notes.push(EnunuNote {
                lyric: "R".into(),
                length: phone.position - phones[p - 1].end,
                note_num: phones[p - 1].tone,
                ..Default::default()
            });
        }
        notes.push(EnunuNote {
            lyric: phone.phoneme.clone(),
            length: phone.duration,
            note_num: phone.tone,
            style_shift: phone.tone_shift,
            timbre: style_timbre(phone, config),
            // C# casts before multiplying, so velocities below 100% are written as 0.
            velocity: (phone.velocity as i32) * 100,
            ..Default::default()
        });
    }
    notes.push(EnunuNote { lyric: "R".into(), length: TAIL_TICKS, note_num: phones[phones.len() - 1].tone, ..Default::default() });
    notes
}

/// The UST path is a hash of its content, so an existing file already has the right notes.
fn ensure_ust(phrase: &RenderPhrase, config: &EnunuConfig, ust_path: &Path) -> anyhow::Result<()> {
    if ust_path.exists() {
        return Ok(());
    }
    let notes = phrase_to_enunu_notes(&phrase.phones, config);
    let singer = phrase.singer.as_ref().ok_or_else(|| anyhow::anyhow!("Object reference not set to an instance of an object."))?;
    // Using the first note's tempo as the UST tempo, as C# does.
    write_ust(&notes, phrase.phones[0].tempo, &singer.location(), ust_path)
}

/// Lengths of the head and tail rests that the UST adds around the phrase.
fn head_tail_ms(phrase: &RenderPhrase) -> (f64, f64) {
    let head_ms = phrase.position_ms - phrase.time_axis.tick_pos_to_ms_pos((phrase.position - HEAD_TICKS) as f64);
    let tail_ms = phrase.time_axis.tick_pos_to_ms_pos((phrase.end + TAIL_TICKS) as f64) - phrase.end_ms;
    (head_ms, tail_ms)
}

fn head_tail_frames(phrase: &RenderPhrase, config: &EnunuConfig) -> (usize, usize) {
    let (head_ms, tail_ms) = head_tail_ms(phrase);
    let frames = |ms: f64| (ms / config.frame_period).round_ties_even().max(0.0) as usize;
    (frames(head_ms), frames(tail_ms))
}

/// Time of a server frame. Frame 0 is the start of the UST, whose first note is the
/// `HEAD_TICKS`-long rest before the phrase.
fn frame_ms(phrase: &RenderPhrase, frame_period: f64, frame: usize) -> f64 {
    phrase.time_axis.tick_pos_to_ms_pos((phrase.position - HEAD_TICKS) as f64) + frame as f64 * frame_period
}

#[allow(clippy::too_many_arguments)]
fn sample_curve(
    phrase: &RenderPhrase,
    curve: Option<&[f32]>,
    default_value: f64,
    frame_period: f64,
    length: usize,
    head_frames: usize,
    tail_frames: usize,
    convert: impl Fn(f64) -> f64,
) -> Vec<f64> {
    let mut result = vec![default_value; length];
    let Some(curve) = curve else {
        return result;
    };
    for (i, value) in result.iter_mut().enumerate().take(length.saturating_sub(tail_frames)).skip(head_frames) {
        let ticks = phrase.time_axis.ms_pos_to_tick_pos(frame_ms(phrase, frame_period, i)) - (phrase.position - phrase.leading);
        let index = (ticks / PITCH_INTERVAL).max(0) as usize;
        if let Some(&point) = curve.get(index) {
            *value = convert(point as f64);
        }
    }
    result
}

/// The editor pitch in Hz for each server frame; 0 in the head and tail rests.
fn editor_f0(phrase: &RenderPhrase, config: &EnunuConfig, frames: usize) -> Vec<f64> {
    let (head_frames, tail_frames) = head_tail_frames(phrase, config);
    sample_curve(phrase, Some(phrase.pitches.as_slice()), 0.0, config.frame_period, frames, head_frames, tail_frames, |x| {
        music_math::tone_to_freq(x * 0.01)
    })
}

/// Tone for every frame. Frames without pitch (f0 = 0: consonants, breaths) take the tone
/// interpolated between the pitched frames around them, so loading the pitch also replaces the
/// curve there instead of leaving what was drawn for the old notes. `None` when no frame has pitch.
pub fn f0_to_tones(f0: &[f64]) -> Option<Vec<f32>> {
    let mut tones = vec![0f32; f0.len()];
    let mut prev: Option<usize> = None;
    for i in 0..f0.len() {
        if f0[i] <= 0.0 {
            continue;
        }
        tones[i] = music_math::freq_to_tone(f0[i]) as f32;
        let start = prev.map_or(0, |p| p + 1);
        for k in start..i {
            tones[k] = match prev {
                None => tones[i],
                Some(p) => tones[p] + (tones[i] - tones[p]) * (k - p) as f32 / (i - p) as f32,
            };
        }
        prev = Some(i);
    }
    let last = prev?;
    for k in last + 1..f0.len() {
        tones[k] = tones[last];
    }
    Some(tones)
}

fn build_pitch_result(phrase: &RenderPhrase, config: &EnunuConfig, f0: &[f64]) -> Option<RenderPitchResult> {
    let tones = f0_to_tones(f0)?;
    let phones = &phrase.phones;
    if phones.is_empty() {
        return None;
    }
    let mut ticks = Vec::with_capacity(f0.len());
    let mut voiced = Vec::with_capacity(f0.len());
    let mut phone = 0;
    for i in 0..f0.len() {
        let tick = (phrase.time_axis.ms_pos_to_tick_pos(frame_ms(phrase, config.frame_period, i)) - phrase.position) as f32;
        // The head and tail rests and the rests inside a merged phrase are silence; everything
        // within the phonemes is written back.
        while phone < phones.len() - 1 && tick >= phones[phone].end as f32 {
            phone += 1;
        }
        voiced.push(tick >= phones[phone].position as f32 && tick < phones[phone].end as f32);
        ticks.push(tick);
    }
    Some(RenderPitchResult { ticks, tones, retake_mask: None, voiced: Some(voiced) })
}

pub struct EnunuRenderer;

impl EnunuRenderer {
    /// Has the server write the phrase's npy files (f0, and mel / vuv or spectrogram / aperiodicity).
    fn ensure_acoustic_features(
        &self,
        phrase: &RenderPhrase,
        config: &EnunuConfig,
        paths: &EnunuPaths,
        features: Option<&EnunuServerFeatures>,
    ) -> anyhow::Result<()> {
        if features.is_some_and(|f| f.supports_pitch()) {
            // The server caches features itself, so ask every time: the npy files depend on the pitch.
            return self.run_acoustic_with_editor_pitch(phrase, config, paths);
        }
        let has_npy = if config.uses_synthe() {
            paths.f0_path().exists() && paths.mel_path().exists() && paths.vuv_path().exists()
        } else {
            paths.f0_path().exists() && paths.sp_path().exists() && paths.ap_path().exists()
        };
        if !has_npy {
            log::info!("Starting enunu acoustic \"{}\"", paths.ust_path().display());
            ensure_ust(phrase, config, &paths.ust_path())?;
            EnunuConnection::inst().acoustic(&path_text(&paths.ust_path()), &paths.voicebank_name_hash)?;
        }
        Ok(())
    }

    /// The server's vocoder writes the wav.
    fn synthesize_on_server(&self, phrase: &RenderPhrase, config: &EnunuConfig, paths: &EnunuPaths) -> anyhow::Result<()> {
        let frames = npy::load_1d(&paths.f0_path())?.len();
        // Always write it: synthe replaces the cached pitch with this file, and a stale one would
        // win. It is also how models without lf0 conditioning get the editor pitch.
        npy::save_1d(&paths.editor_f0_path(), &editor_f0(phrase, config, frames))?;
        EnunuConnection::inst().synthe(&path_text(&paths.ust_path()), &path_text(&paths.wav_path), &paths.voicebank_name_hash)?;
        Ok(())
    }

    /// WORLD synthesis from the server's spectrogram and aperiodicity, with the editor pitch and curves.
    fn synthesize_with_world(&self, phrase: &RenderPhrase, config: &EnunuConfig, paths: &EnunuPaths) -> anyhow::Result<()> {
        let f0 = npy::load_1d(&paths.f0_path())?;
        let (sp, sp_width) = npy::load_2d(&paths.sp_path())?;
        let (ap, _) = npy::load_2d(&paths.ap_path())?;
        let total_frames = f0.len();
        let (head_frames, tail_frames) = head_tail_frames(phrase, config);
        let mut editor_f0 = editor_f0(phrase, config, total_frames);
        let curve = |curve: &Option<Arc<Vec<f32>>>, default_value: f64, convert: fn(f64) -> f64| {
            sample_curve(phrase, curve.as_deref().map(Vec::as_slice), default_value, config.frame_period, total_frames, head_frames, tail_frames, convert)
        };
        let gender = curve(&phrase.gender, 0.5, |x| 0.5 + 0.005 * x);
        let tension = curve(&phrase.tension, 0.5, |x| 0.5 + 0.005 * x);
        let breathiness = curve(&phrase.breathiness, 0.5, |x| 0.5 + 0.005 * x);
        let voicing = curve(&phrase.voicing, 1.0, |x| 0.01 * x);
        let fft_size = (sp_width.max(1) - 1) * 2;
        for (editor, &model) in editor_f0.iter_mut().zip(&f0) {
            if model < 50.0 {
                *editor = 0.0;
            }
        }
        let controls = Controls { gender: Some(&gender), tension: Some(&tension), breathiness: Some(&breathiness), voicing: Some(&voicing) };
        let samples = world_synthesize(&editor_f0, Spectrum::Sp(&sp), Aperiodicity::Ap(&ap), fft_size, config.frame_period, config.sample_rate, &controls);
        let mut floats: Vec<f32> = samples.into_iter().map(|s| s as f32).collect();
        correct_sample_scale(&mut floats);
        if config.sample_rate != 44100 {
            // C# resamples with NWaves; the WDL resampler of the audio crate is used instead.
            floats = get_samples(Box::new(VecSampleProvider::new(Arc::new(floats), config.sample_rate as u32, 1)));
        }
        write_mono16_wav(&paths.wav_path, &floats)?;
        Ok(())
    }

    /// ENUNUServer 2: pitch, then acoustic_f0, so the voice follows the editor pitch. Models
    /// without an lf0_model ignore the editor pitch in acoustic_f0 but would still miss the
    /// server's cache on every pitch edit, so they use plain acoustic and get the pitch in synthe.
    fn run_acoustic_with_editor_pitch(&self, phrase: &RenderPhrase, config: &EnunuConfig, paths: &EnunuPaths) -> anyhow::Result<()> {
        let connection = EnunuConnection::inst();
        let ust_path = path_text(&paths.ust_path());
        log::info!("Starting enunu acoustic \"{ust_path}\"");
        ensure_ust(phrase, config, &paths.ust_path())?;
        let mut frames = 0;
        if connection.lf0_conditioning(&paths.voicebank_name_hash) != Some(false) {
            frames = connection.pitch(&ust_path, &paths.voicebank_name_hash)?.result.n_frames.max(0) as usize;
        }
        if connection.lf0_conditioning(&paths.voicebank_name_hash) == Some(true) {
            connection.acoustic_f0(&ust_path, &paths.voicebank_name_hash, &editor_f0(phrase, config, frames))?;
        } else {
            connection.acoustic(&ust_path, &paths.voicebank_name_hash)?;
        }
        Ok(())
    }

    fn rendered_pitch(&self, phrase: &RenderPhrase) -> anyhow::Result<Option<RenderPitchResult>> {
        let features = EnunuConnection::inst().get_features()?;
        let paths = prepare_paths(phrase)?;
        let config = singer_config(phrase)?;
        let mut f0_path = paths.f0_path();
        if features.is_some_and(|f| f.supports_pitch()) {
            // Only the pitch model runs, so this works before the phrase has been rendered.
            let pitch = ensure_ust(phrase, &config, &paths.ust_path())
                .and_then(|_| EnunuConnection::inst().pitch(&path_text(&paths.ust_path()), &paths.voicebank_name_hash));
            match pitch {
                Ok(pitch) => f0_path = PathBuf::from(pitch.result.path_f0.unwrap_or_default()),
                Err(e) => {
                    log::error!("Failed to load the ENUNU pitch of \"{}\": {e:#}", paths.ust_path().display());
                    return Ok(None);
                }
            }
        }
        if !f0_path.is_file() {
            return Ok(None);
        }
        Ok(build_pitch_result(phrase, &config, &npy::load_1d(&f0_path)?))
    }
}

impl Renderer for EnunuRenderer {
    fn name(&self) -> &str {
        ENUNU
    }

    fn singer_type(&self) -> USingerType {
        USingerType::Enunu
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

    /// Keeps phrases together when the rest between them is shorter than `MERGE_GAP_TICKS`, so
    /// short rests do not cut the song into short phrases. The acoustic model's GV post-filter
    /// scales the spectrum by the variance within the phrase, and short phrases come out
    /// over-emphasized. Merging across longer rests made phrases too long to re-render quickly.
    fn should_merge_phrases(&self, _project: &UProject, _track: &UTrack, prev: &UPhoneme, next: &UPhoneme) -> bool {
        next.position - prev.end() < MERGE_GAP_TICKS
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        let (head_ms, tail_ms) = head_tail_ms(phrase);
        Ok(RenderResult {
            samples: None,
            leading_ms: head_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: head_ms + phrase.duration_ms + tail_ms,
        })
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let _guard = RENDER_LOCK.lock();
        if context.cancellation.is_cancelled() {
            return Ok(RenderResult::default());
        }
        let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
        let progress_info = format!("Track {}: {ENUNU} \"{}\"", context.track_no + 1, phonemes.join(" "));
        context.progress.complete(0, &progress_info);
        let features = EnunuConnection::inst().get_features()?;
        let paths = prepare_paths(phrase)?;
        phrase.add_cache_file(&paths.tmp_path);
        phrase.add_cache_file(&paths.wav_path);
        let config = singer_config(phrase)?;
        let mut result = self.layout(phrase)?;
        if !paths.wav_path.exists() {
            self.ensure_acoustic_features(phrase, &config, &paths, features.as_ref())?;
            if context.cancellation.is_cancelled() {
                return Ok(RenderResult::default());
            }
            if config.uses_synthe() {
                self.synthesize_on_server(phrase, &config, &paths)?;
            } else {
                self.synthesize_with_world(phrase, &config, &paths)?;
            }
        }
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        if paths.wav_path.exists() {
            result.samples = Some(get_mono_samples(&open_file(&paths.wav_path)?)?);
            apply_dynamics(phrase, &mut result);
        } else {
            result.samples = Some(Vec::new());
        }
        Ok(result)
    }

    /// C# throws when the server cannot be reached; the trait has no error, so it is logged.
    fn load_rendered_pitch(&self, phrase: &RenderPhrase) -> Option<RenderPitchResult> {
        let _guard = RENDER_LOCK.lock();
        match self.rendered_pitch(phrase) {
            Ok(result) => result,
            Err(e) => {
                log::error!("Failed to load the ENUNU pitch. {e:#}");
                None
            }
        }
    }

    fn suggested_expressions(&self, singer: Option<&SingerRef>, _settings: &URenderSettings) -> Vec<UExpressionDescriptor> {
        let Some(singer) = singer.filter(|s| s.as_any().is::<EnunuSinger>()) else {
            return Vec::new();
        };
        let config = match EnunuConfig::load(Path::new(&singer.location())) {
            Ok(config) => config,
            Err(e) => {
                log::error!("Failed to load the ENUNU config of {}: {e:#}", singer.name());
                return Vec::new();
            }
        };
        config
            .extensions
            .styles
            .iter()
            .map(|(key, style)| {
                UExpressionDescriptor::numerical_with_flag(&style.name, key, style.min, style.max, style.default_value, &format!("{}/{key}", style.flag))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::*;
    use crate::config::StyleFormatEntry;

    fn phone(phoneme: &str, position: i32, duration: i32, tone: i32) -> Arc<RenderPhone> {
        Arc::new(RenderPhone {
            position,
            duration,
            end: position + duration,
            leading: 0,
            position_ms: 0.0,
            duration_ms: 0.0,
            end_ms: 0.0,
            leading_ms: 0.0,
            phoneme: phoneme.into(),
            tone,
            note_index: None,
            tempo: 120.0,
            tempos: Vec::new(),
            preutter_ms: 0.0,
            overlap_ms: 0.0,
            dur_correction_ms: 0.0,
            resampler: None,
            adjusted_tempo: 120.0,
            flags: Vec::new(),
            suffix: String::new(),
            suffix2: None,
            volume: 1.0,
            velocity: 1.0,
            modulation: 0.0,
            direct: false,
            envelope: Vec::new(),
            driven_expressions: None,
            tone_shift: 0,
            oto: None,
            oto2: None,
            hash: 0,
        })
    }

    fn tone_to_freq(tone: f64) -> f64 {
        music_math::tone_to_freq(tone)
    }

    #[test]
    fn f0_to_tones_interpolates_frames_without_pitch() {
        let (a, b) = (tone_to_freq(60.0), tone_to_freq(64.0));

        let tones = f0_to_tones(&[0.0, a, 0.0, 0.0, 0.0, b, 0.0]).unwrap();

        let rounded: Vec<f32> = tones.iter().map(|t| (t * 1000.0).round() / 1000.0).collect();
        assert_eq!(rounded, vec![60.0, 60.0, 61.0, 62.0, 63.0, 64.0, 64.0]);
    }

    #[test]
    fn f0_to_tones_returns_none_without_pitch() {
        assert!(f0_to_tones(&[0.0, 0.0, 0.0]).is_none());
    }

    fn phonemes(notes: &[(i32, i32)]) -> Vec<UPhoneme> {
        notes
            .iter()
            .map(|&(position, duration)| {
                let mut phoneme = UPhoneme::default();
                phoneme.position = position;
                phoneme.duration = duration;
                phoneme
            })
            .collect()
    }

    fn run(start: i32, count: i32) -> Vec<(i32, i32)> {
        (0..count).map(|i| (start + i * 480, 480)).collect()
    }

    fn merge(phonemes: &[UPhoneme], gap_after: usize) -> bool {
        EnunuRenderer.should_merge_phrases(&UProject::default(), &UTrack::default(), &phonemes[gap_after], &phonemes[gap_after + 1])
    }

    #[test]
    fn long_phrases_split_at_long_rest() {
        let phonemes = phonemes(&[run(0, 7), run(480 * 9, 7)].concat());

        assert!(!merge(&phonemes, 6));
    }

    #[test]
    fn rest_shorter_than_half_beat_merges() {
        let phonemes = phonemes(&[run(0, 7), run(480 * 7 + 120, 7)].concat());

        assert!(merge(&phonemes, 6));
    }

    #[test]
    fn half_beat_rest_splits() {
        let phonemes = phonemes(&[run(0, 7), run(480 * 7 + 240, 7)].concat());

        assert!(!merge(&phonemes, 6));
    }

    #[test]
    fn short_phrase_stays_split_at_long_rest() {
        let phonemes = phonemes(&[run(0, 7), run(480 * 9, 1)].concat());

        assert!(!merge(&phonemes, 6));
    }

    #[test]
    fn notes_have_head_and_tail_rests_and_rests_between_merged_phonemes() {
        let phones = vec![phone("a", 0, 480, 60), phone("i", 480, 240, 62), phone("u", 840, 480, 64)];

        let notes = phrase_to_enunu_notes(&phones, &EnunuConfig::default());

        let summary: Vec<(&str, i32, i32, i32)> = notes.iter().map(|n| (n.lyric.as_str(), n.length, n.note_num, n.velocity)).collect();
        assert_eq!(
            summary,
            vec![("R", 240, 60, 0), ("a", 480, 60, 100), ("i", 240, 62, 100), ("R", 120, 62, 0), ("u", 480, 64, 100), ("R", 240, 64, 0)]
        );
    }

    #[test]
    fn velocity_is_truncated_before_scaling() {
        let mut soft = (*phone("a", 0, 480, 60)).clone();
        soft.velocity = 0.8;

        let notes = phrase_to_enunu_notes(&[Arc::new(soft)], &EnunuConfig::default());

        assert_eq!(notes[1].velocity, 0);
    }

    #[test]
    fn style_flags_fill_the_configured_format() {
        let mut styled = (*phone("a", 0, 480, 60)).clone();
        styled.suffix = "Soft".into();
        styled.flags = vec![("emo/happy".into(), Some(30), "happy".into()), ("emo/sad".into(), None, "sad".into())];
        let mut config = EnunuConfig::default();
        config.extensions.style_format = IndexMap::from([(
            "emo".to_string(),
            StyleFormatEntry { format: "{0}_{1}".into(), index: vec!["Happy".into(), "Sad".into()] },
        )]);

        assert_eq!(style_timbre(&styled, &config), "Soft/emo:30_");
    }

    #[test]
    fn style_with_a_value_count_that_does_not_fit_keeps_only_the_key() {
        let mut styled = (*phone("a", 0, 480, 60)).clone();
        styled.flags = vec![("emo/happy".into(), Some(30), "happy".into())];
        let mut config = EnunuConfig::default();
        config.extensions.style_format =
            IndexMap::from([("emo".to_string(), StyleFormatEntry { format: "{0}_{1}".into(), index: vec!["happy".into(), "sad".into()] })]);

        assert_eq!(style_timbre(&styled, &config), "emo:");
    }

    #[test]
    fn format_items_replace_numbered_placeholders() {
        assert_eq!(format_items("{1}-{0}-{2}", &["a".into(), "b".into()]), "b-a-{2}");
    }

    #[test]
    fn suggested_expressions_need_an_enunu_singer() {
        assert!(EnunuRenderer.suggested_expressions(None, &URenderSettings::default()).is_empty());
    }
}
