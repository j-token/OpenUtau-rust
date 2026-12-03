//! `VoicevoxUtils` and the types the engine exchanges.

use std::collections::HashMap;
use std::path::Path;

use indexmap::IndexMap;
use once_cell::sync::Lazy;
use openutau_render::{RenderPhrase, RenderResult};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::client::{VoicevoxClient, VoicevoxError, VoicevoxUrl};
use crate::config::VoicevoxConfig;

pub const VOLC: &str = "volc";
pub const REPM: &str = "repm";
pub const SMOC: &str = "smoc";
pub const HEAD_S: i32 = 1;
pub const TAIL_S: i32 = 1;
pub const FPS: f64 = 93.75;
pub const DEFAULT_ID: &str = "6000";
/// The fewest frames the engine needs to synthesize a segment.
pub const MIN_FRAMES: i32 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoicevoxNote {
    pub lyric: String,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub tone: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Phonemes {
    pub phoneme: String,
    pub frame_length: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoicevoxSynthParams {
    pub f0: Vec<f64>,
    pub volume: Vec<f64>,
    pub phonemes: Vec<Phonemes>,
    #[serde(rename = "volumeScale")]
    pub volume_scale: f64,
    #[serde(rename = "outputSamplingRate")]
    pub output_sampling_rate: i32,
    #[serde(rename = "outputStereo")]
    pub output_stereo: bool,
}

impl Default for VoicevoxSynthParams {
    fn default() -> Self {
        Self { f0: Vec::new(), volume: Vec::new(), phonemes: Vec::new(), volume_scale: 1.0, output_sampling_rate: 24000, output_stereo: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VoicevoxQueryNotes {
    pub key: Option<i32>,
    pub frame_length: i32,
    pub lyric: String,
    /// Index of the note for the phonemizer; -1 for the head and tail pau.
    pub vqnindex: i32,
    pub slur_index: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VoicevoxQueryMain {
    pub notes: Vec<VoicevoxQueryNotes>,
}

#[derive(Serialize)]
struct VoicevoxQueryParams<'a> {
    score: &'a VoicevoxQueryMain,
    frame_audio_query: &'a VoicevoxSynthParams,
}

/// `Phoneme_list`.
pub struct PhonemeList {
    pub vowels: Vec<&'static str>,
    pub consonants: Vec<&'static str>,
    /// Each kana mapped to the vowel kana of its row, in insertion order.
    pub kanas: IndexMap<String, String>,
    pub paus: IndexMap<String, String>,
}

/// C# `string.Split()` without arguments keeps empty entries between repeated spaces, so the
/// kana table also maps "" (to "あ").
const KANA_GROUPS: [&str; 7] = [
    "あ ぁ ば びゃ ゔゃ ヴャ ちゃ だ   でゃ ふぁ が ぐゎ ぐぁ ぎゃ は ひゃ じゃ ぢゃ か くゎ くぁ きゃ ま みゃ な にゃ ぱ ぴゃ ら りゃ さ   しゃ た   つぁ てゃ ゔぁ ヴァ わ   ゎ や  ゃ ざ",
    "い ぃ び びぃ           ち   でぃ      ふぃ ぎ ぐぃ      ぎぃ ひ      じ   ぢ   き くぃ      きぃ み みぃ に      ぴ ぴぃ り りぃ すぃ し   てぃ つぃ      ゔぃ ヴィ うぃ           ずぃ",
    "う ぅ ぶ びゅ ゔゅ ヴュ ちゅ どぅ でゅ ふ   ぐ ぐぅ      ぎゅ    ひゅ じゅ ぢゅ く くぅ      きゅ む みゅ ぬ にゅ ぷ ぴゅ る りゅ す   しゅ とぅ つ   てゅ ゔ   ヴ   うぅ    ゆ  ゅ ず",
    "え ぇ べ びぇ           ちぇ で   でぇ ふぇ げ ぐぇ      ぎぇ へ ひぇ じぇ ぢぇ け くぇ      きぇ め みぇ ね にぇ ぺ ぴぇ れ りぇ せ   しぇ て   つぇ てぇ ゔぇ ヴェ うぇ    いぇ   ぜ",
    "お ぉ ぼ びょ ゔょ ヴョ ちょ ど   でょ ふぉ ご ぐぉ      ぎょ ほ ひょ じょ ぢょ こ くぉ      きょ も みょ の にょ ぽ ぴょ ろ りょ そ   しょ と   つぉ てょ ゔぉ ヴォ うぉ を よ  ょ ぞ",
    "ん",
    "っ",
];

impl PhonemeList {
    fn new() -> Self {
        let mut kanas = IndexMap::new();
        for group in KANA_GROUPS {
            let kanas_in_group: Vec<&str> = group.split(' ').collect();
            let vowel_kana: String = kanas_in_group[0].nfc().collect();
            for kana in &kanas_in_group {
                if !kanas.contains_key(*kana) {
                    kanas.insert(kana.nfc().collect(), vowel_kana.clone());
                }
            }
        }
        let paus = ["R", "pau", "AP", "SP"].iter().map(|p| (p.to_string(), "R".to_string())).collect();
        Self {
            vowels: "a i u e o A I U E O N pau cl".split(' ').collect(),
            consonants: "b by ch d dy f g gw gy h hy j k kw ky m my n ny p py r ry s sh t ts ty v w y z".split(' ').collect(),
            kanas,
            paus,
        }
    }
}

pub static PHONEME_LIST: Lazy<PhonemeList> = Lazy::new(PhonemeList::new);

/// `Dictionary_list`: lyric replacements from the `dictionary.yaml` next to the singer folders.
#[derive(Default)]
pub struct DictionaryList {
    dict: HashMap<String, String>,
}

/// `VoicevoxUtils.dic`, shared by every VOICEVOX singer like the C# static.
pub static DIC: Lazy<RwLock<DictionaryList>> = Lazy::new(Default::default);

impl DictionaryList {
    pub fn loaddic(&mut self, location: &Path) {
        let Some(parent) = location.parent() else {
            log::error!("Failed to read dictionary file. : {} has no parent", location.display());
            return;
        };
        let yaml_path = parent.join("dictionary.yaml");
        if !yaml_path.is_file() {
            return;
        }
        match read_dictionary(&yaml_path) {
            Ok(dict) => self.dict = dict,
            Err(e) => log::error!("Failed to read dictionary file. : {e:#}"),
        }
    }

    pub fn lyric_to_dic(&self, lyric: &str) -> String {
        self.dict.get(lyric).cloned().unwrap_or_else(|| lyric.to_string())
    }

    pub fn is_dic(&self, lyric: &str) -> bool {
        self.dict.contains_key(lyric)
    }
}

/// The YAML holds `list:`, a sequence of maps whose pairs are merged, later pairs winning.
fn read_dictionary(path: &Path) -> anyhow::Result<HashMap<String, String>> {
    let doc: serde_yaml::Value = serde_yaml::from_str(&std::fs::read_to_string(path)?)?;
    let list = doc.get("list").ok_or_else(|| anyhow::anyhow!("The given key 'list' was not present in the dictionary."))?;
    let mut dict = HashMap::new();
    for item in list.as_sequence().into_iter().flatten() {
        for (key, value) in item.as_mapping().into_iter().flatten() {
            dict.insert(yaml_scalar(key), yaml_scalar(value));
        }
    }
    Ok(dict)
}

/// YamlDotNet reads any scalar into a string, and null into a null string, which the lookups
/// return as "".
fn yaml_scalar(value: &serde_yaml::Value) -> String {
    match value {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn loaddic(location: &Path) {
    DIC.write().loaddic(location);
}

fn parse(text: &str) -> anyhow::Result<serde_json::Value> {
    Ok(serde_json::from_str(text)?)
}

fn has_detail(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|o| o.contains_key("detail"))
}

fn score_text(vq_main: &VoicevoxQueryMain) -> String {
    vq_main.notes.iter().map(|n| n.lyric.as_str()).collect::<Vec<_>>().join(" ")
}

fn incorrect_response(value: &serde_json::Value, vq_main: &VoicevoxQueryMain) -> VoicevoxError {
    log::error!("Response was incorrect. : {value}");
    VoicevoxError::new(format!("Response was incorrect. : \n{value}\nScore:{}", score_text(vq_main)))
}

/// `InitializedSpeaker`: initializes the speaker unless the engine already has.
pub fn initialized_speaker(id: &str, skip_reinit: bool) -> anyhow::Result<bool> {
    let client = VoicevoxClient::inst();
    let (text, _) = client.send_request(&VoicevoxUrl::new("GET", "/is_initialized_speaker").query("speaker", id))?;
    let value = parse(&text)?;
    if has_detail(&value) {
        log::error!("Response was incorrect. : {value}");
        return Ok(false);
    }
    let Some(initialized) = value.get("json") else {
        return Ok(false);
    };
    if initialized.as_bool() == Some(true) {
        return Ok(true);
    }
    let skip_reinit = if skip_reinit { "True" } else { "False" };
    let url = VoicevoxUrl::new("POST", "/initialize_speaker").query("speaker", id).query("skip_reinit", skip_reinit);
    let (text, _) = client.send_request(&url)?;
    let value = parse(&text)?;
    if has_detail(&value) {
        log::error!("Response was incorrect. : {value}");
        return Ok(false);
    }
    Ok(true)
}

/// `VoicevoxVoiceBase`: the engine's frame query (phonemes, f0 and volume) for a score.
pub fn voice_base(vq_main: &VoicevoxQueryMain, id: &str) -> anyhow::Result<VoicevoxSynthParams> {
    let body = serde_json::to_string(vq_main).expect("query serializes");
    let url = VoicevoxUrl::new("POST", "/sing_frame_audio_query").query("speaker", id).body(body);
    let (text, _) = VoicevoxClient::inst().send_request(&url)?;
    let value = parse(&text)?;
    if has_detail(&value) {
        return Err(incorrect_response(&value, vq_main).into());
    }
    Ok(serde_json::from_value(value)?)
}

fn query_frames(path: &str, vq_main: &VoicevoxQueryMain, vs_params: &VoicevoxSynthParams, id: &str) -> anyhow::Result<Vec<f64>> {
    let body = serde_json::to_string(&VoicevoxQueryParams { score: vq_main, frame_audio_query: vs_params }).expect("query serializes");
    let url = VoicevoxUrl::new("POST", path).query("speaker", id).body(body);
    let (text, _) = VoicevoxClient::inst().send_request(&url)?;
    let value = parse(&text)?;
    if has_detail(&value) {
        return Err(incorrect_response(&value, vq_main).into());
    }
    Ok(serde_json::from_value(value.get("json").cloned().unwrap_or_default())?)
}

/// `QueryToF0`.
pub fn query_to_f0(vq_main: &VoicevoxQueryMain, vs_params: &VoicevoxSynthParams, id: &str) -> anyhow::Result<Vec<f64>> {
    query_frames("/sing_frame_f0", vq_main, vs_params, id)
}

/// `QueryToVolume`.
pub fn query_to_volume(vq_main: &VoicevoxQueryMain, vs_params: &VoicevoxSynthParams, id: &str) -> anyhow::Result<Vec<f64>> {
    query_frames("/sing_frame_volume", vq_main, vs_params, id)
}

const PLOSIVES: [&str; 9] = ["p", "py", "t", "ty", "ts", "k", "ky", "kw", "ch"];

/// Whether a phoneme, or the romaji of a lyric, starts with a plosive.
pub fn is_plosive(lyric: &str) -> bool {
    !lyric.is_empty() && PLOSIVES.iter().any(|p| lyric.starts_with(p))
}

/// The nearest frame to an absolute position on the absolute frame grid.
pub fn to_frame(ms: f64) -> i32 {
    ((ms / 1000.0) * FPS).round() as i32
}

pub fn snap_ms(ms: f64) -> f64 {
    to_frame(ms) as f64 * 1000.0 / FPS
}

pub fn is_phoneme_note_count_match(phrase: &RenderPhrase) -> bool {
    let lyric_notes = phrase.notes.iter().filter(|note| !is_syllable_vowel_extension_note(&note.lyric)).count();
    phrase.phones.len() == lyric_notes && phrase.phones.iter().all(|p| PHONEME_LIST.kanas.contains_key(&p.phoneme))
}

/// The absolute range (ms) the synthesized frames cover, without the head and tail pau. Synthesis
/// and layout both use it, so the audio and its layout cannot diverge.
pub fn get_synth_span(phrase: &RenderPhrase) -> (f64, f64) {
    if let (Some(first), Some(last)) = (phrase.notes.first(), phrase.notes.last()) {
        if is_phoneme_note_count_match(phrase) {
            return (first.position_ms, last.position_ms + last.duration_ms);
        }
    }
    (phrase.position_ms, phrase.end_ms)
}

/// The layout of a phrase whose synthesized frames span `start_ms` to `end_ms`.
pub fn compute_layout(start_ms: f64, end_ms: f64, leading_ms: f64) -> RenderResult {
    let frame_ms = 1000.0 / FPS;
    let head_frames = (HEAD_S as f64 * FPS).round_ties_even() as i32;
    let tail_frames = (TAIL_S as f64 * FPS).round_ties_even() as i32;
    const ALIGNMENT_FRAMES: i32 = 1;

    let correction_ms = (head_frames + ALIGNMENT_FRAMES) as f64 * frame_ms;
    let snapped_start_ms = snap_ms(start_ms);
    RenderResult {
        samples: None,
        leading_ms,
        position_ms: snapped_start_ms - correction_ms,
        estimated_length_ms: correction_ms + leading_ms + (end_ms - snapped_start_ms) + tail_frames as f64 * frame_ms,
    }
}

/// The end frame of a segment starting at `start_frame`. Segments chain through their start
/// frames so rounding never accumulates, and `min_length` keeps a segment long enough for the
/// engine.
pub fn to_end_frame(start_frame: i32, end_ms: f64, is_plosive: bool, min_length: i32) -> i32 {
    let exact_end = (end_ms / 1000.0) * FPS;
    let end_frame = if is_plosive { exact_end.ceil() as i32 } else { exact_end.round() as i32 };
    end_frame.max(start_frame + min_length)
}

fn pau_frames(seconds: i32) -> i32 {
    (seconds as f64 * FPS).round() as i32
}

/// `NoteGroupsToVQuery`: the score of a phrase, framed between a head and a tail pau.
pub fn note_groups_to_vquery(v_notes: &[VoicevoxNote], pitch_slur: bool) -> VoicevoxQueryMain {
    let dic = DIC.read();
    let mut notes = vec![VoicevoxQueryNotes { lyric: String::new(), frame_length: pau_frames(HEAD_S), key: None, vqnindex: -1, slur_index: 0 }];
    let mut slur_index = 0;
    let mut last_lyric = String::new();
    let mut cursor = v_notes.first().map_or(0, |note| to_frame(note.position_ms));
    for (index, note) in v_notes.iter().enumerate() {
        let mut lyric = dic.lyric_to_dic(&note.lyric);
        let is_extension = is_syllable_vowel_extension_note(&note.lyric);
        // With slurs in the pitch, an extension note sings the vowel kana of the note before.
        if is_extension && pitch_slur {
            if index > 0 && !last_lyric.is_empty() {
                if let Some(vowel_kana) = PHONEME_LIST.kanas.get(&last_lyric) {
                    lyric = vowel_kana.clone();
                    slur_index += 1;
                }
            } else {
                slur_index = 0;
            }
        } else {
            slur_index = 0;
            last_lyric = note.lyric.clone();
        }
        // Synthesis adds a slur to the note before, so a merged note needs no minimum length.
        let merge = is_extension && !pitch_slur;
        let start_frame = cursor;
        let end_ms = note.position_ms + note.duration_ms;
        let plosive = is_plosive(&openutau_classic::romaji::to_romaji(&lyric));
        let end_frame = to_end_frame(start_frame, end_ms, plosive, if merge { 0 } else { MIN_FRAMES });
        let length = end_frame - start_frame;
        cursor = end_frame;

        if merge {
            notes.last_mut().expect("head pau").frame_length += length;
            continue;
        }
        let key = (!lyric.is_empty()).then_some(note.tone);
        notes.push(VoicevoxQueryNotes { lyric, frame_length: length, key, vqnindex: index as i32, slur_index });
    }
    notes.push(VoicevoxQueryNotes { lyric: String::new(), frame_length: pau_frames(TAIL_S), key: None, vqnindex: -1, slur_index: 0 });

    let total_ms: f64 = v_notes.iter().map(|n| n.duration_ms).sum();
    let expected_frames = ((total_ms / 1000.0) * FPS).round() as i32;
    let actual_frames: i32 = notes[1..notes.len() - 1].iter().map(|n| n.frame_length).sum();
    let diff = expected_frames - actual_frames;
    if diff != 0 {
        let inner = notes.len() - 1;
        match notes[1..inner].iter_mut().rev().find(|n| n.frame_length + diff >= MIN_FRAMES) {
            Some(note) => note.frame_length += diff,
            None => log::warn!(
                "No note could absorb a frame length difference of {diff}. The phrase may drift by {:.1}ms.",
                (diff as f64 / FPS) * 1000.0
            ),
        }
    }
    VoicevoxQueryMain { notes }
}

/// Raises the f0 of slurred notes by their interval from the note the slur starts on.
pub fn adjust_f0_for_slur(vq_main: &VoicevoxQueryMain, f0: &mut [f64]) {
    let mut offset = 0usize;
    let mut base_key = None;
    for note in &vq_main.notes {
        let start = offset;
        let end = f0.len().min(offset + note.frame_length.max(0) as usize);
        if let Some(key) = note.key {
            if note.slur_index == 0 {
                base_key = Some(key);
            } else if let Some(base) = base_key.filter(|_| note.slur_index > 0) {
                let delta = key - base;
                if delta != 0 {
                    let factor = 2f64.powf(delta as f64 / 12.0);
                    for value in f0.iter_mut().take(end).skip(start) {
                        *value *= factor;
                    }
                }
            }
        }
        offset += note.frame_length.max(0) as usize;
        if offset >= f0.len() {
            break;
        }
    }
}

/// Curve values on the engine frames: `length` frames of which the first `head_frames` and the
/// last `tail_frames` take the curve's first and last value. C# logs and returns what it has
/// filled when the lengths do not fit.
#[allow(clippy::too_many_arguments)]
pub fn sample_curve(
    phrase: &RenderPhrase,
    curve: Option<&[f32]>,
    default_value: f64,
    frame_ms: f64,
    length: usize,
    head_frames: usize,
    tail_frames: usize,
    offset: f64,
    convert: impl Fn(f64) -> f64,
) -> Vec<f64> {
    const INTERVAL: i32 = 5;
    let mut result = vec![0.0; length];
    let Some(curve) = curve else {
        return vec![default_value; length];
    };
    let synth_start_ms = snap_ms(get_synth_span(phrase).0);
    let body_frames = length as i64 - head_frames as i64 - tail_frames as i64;
    for i in 0..body_frames.max(0) as usize {
        let pos_ms = synth_start_ms - phrase.leading_ms + (i as f64 * frame_ms) + offset;
        let ticks = phrase.time_axis.ms_pos_to_tick_pos(pos_ms) - (phrase.position - phrase.leading);
        let index = ((ticks as f64 / INTERVAL as f64) as i32).max(0) as usize;
        if let Some(&value) = curve.get(index) {
            result[i + head_frames] = convert(value as f64);
        }
    }
    let (Some(&first), Some(&last)) = (curve.first(), curve.last()) else {
        log::error!("SampleCurve (IndexOutOfRangeException): empty curve");
        return result;
    };
    if head_frames > length {
        log::error!("SampleCurve (ArgumentException): {head_frames} head frames in {length}");
        return result;
    }
    result[..head_frames].fill(convert(first as f64));
    if tail_frames > length {
        log::error!("SampleCurve (ArgumentException): {tail_frames} tail frames in {length}");
        return result;
    }
    result[length - tail_frames..].fill(convert(last as f64));
    result
}

pub fn is_kana(s: &str) -> bool {
    PHONEME_LIST.kanas.contains_key(s)
}

pub fn is_pau(s: &str) -> bool {
    PHONEME_LIST.paus.contains_key(s)
}

pub fn is_vowel(s: &str) -> bool {
    PHONEME_LIST.vowels.contains(&s)
}

pub fn is_consonant(s: &str) -> bool {
    PHONEME_LIST.consonants.contains(&s)
}

pub fn try_get_pau(s: &str) -> Option<&'static str> {
    PHONEME_LIST.paus.get(s).map(String::as_str)
}

/// `getBaseSingerID`.
pub fn base_singer_id(config: Option<&VoicevoxConfig>) -> String {
    let Some(config) = config else {
        return DEFAULT_ID.into();
    };
    let Some(base_styles) = &config.base_singer_style else {
        return DEFAULT_ID.into();
    };
    base_styles
        .iter()
        .find(|(name, style)| *name == config.base_singer_name && style.name == config.base_singer_style_name)
        .map_or_else(|| DEFAULT_ID.into(), |(_, style)| style.id.to_string())
}

pub fn is_syllable_vowel_extension_note(lyric: &str) -> bool {
    lyric.starts_with('+') || lyric.starts_with('-')
}

/// The lyric of a note as the engine sings it: its last space-separated part when that is a pau
/// (none), a dictionary entry or a kana, kept whole for extension notes, and none otherwise.
pub fn engine_lyric(lyric: &str) -> String {
    let lyric: String = lyric.nfc().collect();
    let last = lyric.split(' ').next_back().unwrap_or("");
    if is_syllable_vowel_extension_note(last) {
        return lyric;
    }
    if is_pau(last) {
        return String::new();
    }
    let dic = DIC.read();
    if dic.is_dic(last) {
        return dic.lyric_to_dic(last);
    }
    if is_kana(last) {
        return last.to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME_MS: f64 = 1000.0 / FPS;

    fn note(lyric: &str, position_ms: f64, duration_ms: f64, tone: i32) -> VoicevoxNote {
        VoicevoxNote { lyric: lyric.into(), position_ms, duration_ms, tone }
    }

    #[test]
    fn compute_layout_estimated_length_covers_head_and_tail() {
        let layout = compute_layout(2000.0, 3000.0, 0.0);

        let slot_start = layout.position_ms - layout.leading_ms;
        let slot_end = slot_start + layout.estimated_length_ms;
        assert!((slot_start - (snap_ms(2000.0) - 95.0 * FRAME_MS)).abs() < 1e-6);
        assert!(slot_end >= 3000.0 + 94.0 * FRAME_MS - FRAME_MS);
        assert!(layout.estimated_length_ms > 1000.0 + 1900.0);
    }

    #[test]
    fn compute_layout_position_is_snapped_to_frame_grid() {
        let layout = compute_layout(2003.0, 3000.0, 0.0);

        assert!((layout.position_ms - (188.0 * FRAME_MS - 95.0 * FRAME_MS)).abs() < 1e-6);
    }

    #[test]
    fn compute_layout_nearby_starts_share_the_same_frame() {
        let a = compute_layout(2000.0, 3000.0, 0.0);
        let b = compute_layout(2000.0 + FRAME_MS * 0.4, 3000.0, 0.0);

        assert!((a.position_ms - b.position_ms).abs() < 1e-6);
    }

    #[test]
    fn compute_layout_leading_is_included_in_length() {
        let without = compute_layout(2000.0, 3000.0, 0.0);
        let with = compute_layout(2000.0, 3000.0, 50.0);

        assert_eq!(with.leading_ms, 50.0);
        assert!((with.estimated_length_ms - (without.estimated_length_ms + 50.0)).abs() < 1e-6);
    }

    #[test]
    fn kana_table_maps_kana_to_vowel_row_and_keeps_the_empty_entry() {
        assert_eq!(PHONEME_LIST.kanas["きゃ"], "あ");
        assert_eq!(PHONEME_LIST.kanas["ず"], "う");
        assert_eq!(PHONEME_LIST.kanas["ん"], "ん");
        assert_eq!(PHONEME_LIST.kanas[""], "あ");
        assert_eq!(try_get_pau("SP"), Some("R"));
        assert!(!is_kana("ka"));
    }

    #[test]
    fn plosive_check_reads_the_phoneme_prefix() {
        assert!(is_plosive("ka"));
        assert!(is_plosive("cho"));
        assert!(!is_plosive("sa"));
        assert!(!is_plosive(""));
    }

    #[test]
    fn end_frame_rounds_away_from_zero_and_ceils_plosives() {
        assert_eq!(to_end_frame(0, 16.0, false, 0), 2);
        assert_eq!(to_end_frame(0, 10.0, true, 0), 1);
        assert_eq!(to_end_frame(10, 16.0, false, 2), 12);
        assert_eq!(to_frame(-16.0), -2);
    }

    #[test]
    fn vquery_frames_notes_between_head_and_tail_pau() {
        let notes = [note("か", 1000.0, 500.0, 60), note("あ", 1500.0, 500.0, 62)];

        let query = note_groups_to_vquery(&notes, false);

        let summary: Vec<(String, Option<i32>, i32, i32)> =
            query.notes.iter().map(|n| (n.lyric.clone(), n.key, n.frame_length, n.vqnindex)).collect();
        assert_eq!(
            summary,
            vec![
                (String::new(), None, 94, -1),
                ("か".into(), Some(60), 47, 0),
                ("あ".into(), Some(62), 47, 1),
                (String::new(), None, 94, -1),
            ]
        );
    }

    #[test]
    fn vquery_merges_extension_notes_into_the_note_before() {
        let notes = [note("さ", 0.0, 400.0, 60), note("+", 400.0, 400.0, 64)];

        let query = note_groups_to_vquery(&notes, false);

        assert_eq!(query.notes.len(), 3);
        assert_eq!(query.notes[1].frame_length, 75);
    }

    #[test]
    fn vquery_with_pitch_slur_sings_the_vowel_kana_on_extensions() {
        let notes = [note("さ", 0.0, 400.0, 60), note("+", 400.0, 400.0, 64)];

        let query = note_groups_to_vquery(&notes, true);

        assert_eq!(query.notes[2].lyric, "あ");
        assert_eq!(query.notes[2].slur_index, 1);
        assert_eq!(query.notes[2].key, Some(64));
    }

    #[test]
    fn vquery_empty_lyric_has_no_key() {
        let query = note_groups_to_vquery(&[note("", 0.0, 100.0, 60)], false);

        assert_eq!(query.notes[1].key, None);
    }

    #[test]
    fn vquery_serializes_with_csharp_field_names() {
        let query = note_groups_to_vquery(&[note("ら", 0.0, 100.0, 60)], false);

        let json = serde_json::to_string(&query).unwrap();

        assert!(json.starts_with(r#"{"notes":[{"key":null,"frame_length":94,"lyric":"","vqnindex":-1,"slur_index":0},{"key":60,"#), "{json}");
    }

    #[test]
    fn synth_params_read_engine_field_names() {
        let json = r#"{"f0":[0.0,440.0],"volume":[0.1,0.2],"phonemes":[{"phoneme":"pau","frame_length":2,"note_id":null}],"volumeScale":1.0,"outputSamplingRate":24000,"outputStereo":false}"#;

        let params: VoicevoxSynthParams = serde_json::from_str(json).unwrap();

        assert_eq!(params.f0, vec![0.0, 440.0]);
        assert_eq!(params.phonemes, vec![Phonemes { phoneme: "pau".into(), frame_length: 2 }]);
        assert_eq!(params.output_sampling_rate, 24000);
    }

    #[test]
    fn slurred_f0_is_raised_by_the_interval_from_the_slur_start() {
        let query = VoicevoxQueryMain {
            notes: vec![
                VoicevoxQueryNotes { key: Some(60), frame_length: 2, slur_index: 0, ..Default::default() },
                VoicevoxQueryNotes { key: Some(72), frame_length: 2, slur_index: 1, ..Default::default() },
            ],
        };
        let mut f0 = vec![100.0, 100.0, 100.0, 100.0];

        adjust_f0_for_slur(&query, &mut f0);

        assert_eq!(f0, vec![100.0, 100.0, 200.0, 200.0]);
    }

    #[test]
    fn dictionary_yaml_merges_list_items_and_empty_values() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dictionary.yaml"), "list:\n- la: ら\n- li: り\n  x: ~\n").unwrap();
        let mut dic = DictionaryList::default();

        dic.loaddic(&dir.path().join("singer"));

        assert_eq!(dic.lyric_to_dic("la"), "ら");
        assert_eq!(dic.lyric_to_dic("li"), "り");
        assert_eq!(dic.lyric_to_dic("x"), "");
        assert!(dic.is_dic("x"));
        assert_eq!(dic.lyric_to_dic("lu"), "lu");
    }
}
