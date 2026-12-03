//! `DiffSingerScript.cs`: exports the phrases of a part as a DiffSinger `.ds` script.

use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail};
use openutau_core::ustx::{abbr, UProject, UVoicePart};
use openutau_core::util::music_math;
use openutau_ml::onnx;
use openutau_render::{phrases_from_part, RenderPhone, RenderPhrase};

use crate::renderer::gender_scales;
use crate::singer::DiffSingerSinger;
use crate::utils::{self, ENE, HEAD_FRAMES, TAIL_FRAMES, VELC};
use crate::variance_patch::VarianceResult;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DsScriptExportOptions {
    pub export_pitch: bool,
    pub export_variance: bool,
}

impl Default for DsScriptExportOptions {
    fn default() -> Self {
        DsScriptExportOptions { export_pitch: true, export_variance: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffSingerScript {
    pub offset_ms: f64,
    pub text: Vec<String>,
    pub ph_seq: Vec<String>,
    pub ph_dur_ms: Vec<f64>,
    pub ph_num: Vec<i32>,
    pub note_seq: Vec<i32>,
    pub note_dur_ms: Vec<f64>,
    pub note_slur: Vec<i32>,
    pub f0_seq: Option<Vec<f64>>,
    pub frame_ms: f64,
    pub gender: Option<Vec<f64>>,
    pub velocity: Option<Vec<f64>>,
    pub energy: Option<Vec<f64>>,
    pub breathiness: Option<Vec<f64>>,
    pub voicing: Option<Vec<f64>>,
    pub tension: Option<Vec<f64>>,
}

/// The ticks below a note start that still count as that note's phonemes.
const NOTE_START_TOLERANCE: i32 = 4;

/// Phonemes per note: the head "SP" counts for the first note, a gap "SP" for the note whose
/// phonemes it follows, and the tail "SP" is a note of its own.
fn count_ph_num(phones: &[Arc<RenderPhone>], sung_note_positions: &[i32]) -> Vec<i32> {
    let mut ph_num = Vec::with_capacity(sung_note_positions.len() + 2);
    let mut prev_note_ph_id = 0;
    let mut ph_id = 0;
    for &note_position in sung_note_positions {
        while ph_id < phones.len() && phones[ph_id].position < note_position - NOTE_START_TOLERANCE {
            ph_id += 1;
        }
        ph_num.push((ph_id - prev_note_ph_id) as i32);
        prev_note_ph_id = ph_id;
    }
    ph_num.push((phones.len() - prev_note_ph_id) as i32);
    ph_num.push(1);
    ph_num[0] += 1;

    for i in 1..phones.len() {
        if phones[i].position_ms <= phones[i - 1].end_ms {
            continue;
        }
        let owner = sung_note_positions
            .iter()
            .position(|&note_position| phones[i - 1].position < note_position - NOTE_START_TOLERANCE)
            .unwrap_or(sung_note_positions.len());
        ph_num[owner] += 1;
    }
    ph_num
}

impl DiffSingerScript {
    pub fn new(phrase: &RenderPhrase, options: &DsScriptExportOptions) -> anyhow::Result<DiffSingerScript> {
        let singer = phrase
            .singer
            .as_ref()
            .and_then(|singer| singer.as_any().downcast_ref::<DiffSingerSinger>())
            .ok_or_else(|| anyhow!("Singer is not DiffSingerSinger."))?;
        let Some(first_phone) = phrase.phones.first() else {
            bail!("DiffSinger script export requires at least one phoneme.");
        };
        let frame_ms = singer.ds_config.frame_ms() as f64;
        let head_ms = utils::head_ms(frame_ms) as f64;
        let tail_ms = utils::tail_ms(frame_ms) as f64;

        let sung_notes: Vec<_> = utils::notes_for_pitch(phrase).into_iter().filter(|n| !n.lyric.starts_with('+')).collect();
        let mut text = vec!["SP".to_string()];
        text.extend(sung_notes.iter().map(|n| n.lyric.clone()));
        text.push("SP".into());

        let segments = utils::padded_segments(phrase, frame_ms, HEAD_FRAMES, TAIL_FRAMES);
        let ph_seq: Vec<String> = segments.iter().map(|s| s.phoneme.clone()).collect();
        let ph_dur_ms: Vec<f64> = segments.iter().map(|s| s.duration_ms).collect();

        let sung_note_positions: Vec<i32> = sung_notes.iter().map(|n| n.position).collect();
        let ph_num = count_ph_num(&phrase.phones, &sung_note_positions);

        let (note_seq, note_dur_ms, note_slur) = utils::script_note_timeline(phrase, head_ms, tail_ms)?;

        let ph_dur_frames = utils::durations_ms_to_frames(ph_dur_ms.iter().copied(), frame_ms)?;
        let head_frames = ph_dur_frames[0] as usize;
        let tail_frames = ph_dur_frames[ph_dur_frames.len() - 1] as usize;
        let total_frames = ph_dur_frames.iter().sum::<i32>() as usize;
        let sample = |curve: Option<&[f32]>, convert: &dyn Fn(f64) -> f64| {
            utils::sample_curve(phrase, curve, 0.0, frame_ms, total_frames, head_frames, tail_frames, convert)
        };

        let f0_seq = options
            .export_pitch
            .then(|| sample(Some(phrase.pitches.as_slice()), &|x| music_math::tone_to_freq(x * 0.01)));

        let curve = |abbr: &str| phrase.curves.iter().find(|(curve_abbr, _)| curve_abbr == abbr).map(|(_, values)| values.as_slice());
        let velocity = curve(VELC).map(|values| sample(Some(values), &|x| 2f64.powf((x - 100.0) / 100.0)));

        let mut gender = None;
        if singer.ds_config.use_key_shift_embed {
            let range = singer
                .ds_config
                .random_pitch_shifting_range
                .as_deref()
                .filter(|range| range.len() >= 2)
                .ok_or_else(|| anyhow!("\"augmentation_args.random_pitch_shifting.range\" is missing in dsconfig.yaml"))?;
            let (positive_scale, negative_scale) = gender_scales(range);
            gender = Some(sample(phrase.gender.as_deref().map(Vec::as_slice), &|x| {
                if x < 0.0 {
                    -x * positive_scale as f64
                } else {
                    -x * negative_scale as f64
                }
            }));
        }

        let mut energy = None;
        let mut breathiness = None;
        let mut voicing = None;
        let mut tension = None;
        if options.export_variance && singer.has_variance_predictor() {
            let _dml_scope = onnx::enter_dml_scope();
            let predictor = singer.variance_predictor()?.ok_or_else(|| anyhow!("This singer has no variance predictor."))?;
            let result = predictor.process(phrase, singer.subbank_list())?;
            let layout = FrameLayout { frame_ms, total_frames, head_frames, tail_frames };
            let export_curve = |predicted: &Option<Vec<f32>>, user_curve: Option<&[f32]>, abbr: &str| {
                predicted.as_deref().map(|predicted| variance_curve(phrase, predicted, &result, user_curve, abbr, &layout))
            };
            energy = export_curve(&result.energy, curve(ENE), ENE);
            breathiness = export_curve(&result.breathiness, phrase.breathiness.as_deref().map(Vec::as_slice), abbr::BREC);
            voicing = export_curve(&result.voicing, phrase.voicing.as_deref().map(Vec::as_slice), abbr::VOIC);
            tension = export_curve(&result.tension, phrase.tension.as_deref().map(Vec::as_slice), abbr::TENC);
        }

        Ok(DiffSingerScript {
            offset_ms: first_phone.position_ms - head_ms,
            text,
            ph_seq,
            ph_dur_ms,
            ph_num,
            note_seq,
            note_dur_ms,
            note_slur,
            f0_seq,
            frame_ms,
            gender,
            velocity,
            energy,
            breathiness,
            voicing,
            tension,
        })
    }

    pub fn to_raw(&self) -> RawDiffSingerScript {
        RawDiffSingerScript::new(self)
    }
}

struct FrameLayout {
    frame_ms: f64,
    total_frames: usize,
    head_frames: usize,
    tail_frames: usize,
}

/// The predicted curve on the script's frames with the user curve applied, as the renderer feeds it.
fn variance_curve(
    phrase: &RenderPhrase,
    predicted: &[f32],
    result: &VarianceResult,
    user_curve: Option<&[f32]>,
    abbr: &str,
    layout: &FrameLayout,
) -> Vec<f64> {
    let resampled = utils::resample_padded_curve(
        predicted,
        layout.total_frames,
        result.head_frames,
        result.tail_frames,
        layout.head_frames,
        layout.tail_frames,
        result.frame_ms,
        layout.frame_ms as f32,
    )
    .unwrap_or_default();
    let user_sampled =
        utils::sample_curve(phrase, user_curve, 0.0, layout.frame_ms, layout.total_frames, layout.head_frames, layout.tail_frames, |x| x);
    resampled.iter().zip(user_sampled).map(|(&p, u)| utils::apply_variance_delta(abbr, p, u as f32) as f64).collect()
}

/// The `.ds` JSON object: every array as one space-separated string.
#[derive(Clone, Debug, PartialEq)]
pub struct RawDiffSingerScript {
    pub offset: f64,
    pub text: String,
    pub ph_seq: String,
    pub ph_dur: String,
    pub ph_num: String,
    pub note_seq: String,
    pub note_dur: String,
    pub note_dur_seq: String,
    pub note_slur: String,
    pub is_slur_seq: String,
    pub f0_seq: Option<String>,
    pub f0_timestep: String,
    pub input_type: String,
    pub gender_timestep: Option<String>,
    pub gender: Option<String>,
    pub velocity_timestep: Option<String>,
    pub velocity: Option<String>,
    pub energy_timestep: Option<String>,
    pub energy: Option<String>,
    pub breathiness_timestep: Option<String>,
    pub breathiness: Option<String>,
    pub voicing_timestep: Option<String>,
    pub voicing: Option<String>,
    pub tension_timestep: Option<String>,
    pub tension: Option<String>,
}

fn join<T>(values: &[T], format: impl Fn(&T) -> String) -> String {
    values.iter().map(format).collect::<Vec<_>>().join(" ")
}

fn format_ms_as_seconds(ms: f64) -> String {
    format_g9(ms / 1000.0)
}

fn format_value(value: f64) -> String {
    format_fixed(value, 3)
}

impl RawDiffSingerScript {
    pub fn new(script: &DiffSingerScript) -> RawDiffSingerScript {
        let ph_dur = join(&script.ph_dur_ms, |&ms| format_ms_as_seconds(ms));
        let f0_timestep = format_g9(script.frame_ms / 1000.0);
        let timestep_and_values = |values: &Option<Vec<f64>>| match values {
            Some(values) => (Some(f0_timestep.clone()), Some(join(values, |&x| format_value(x)))),
            None => (None, None),
        };
        let (gender_timestep, gender) = timestep_and_values(&script.gender);
        let (velocity_timestep, velocity) = timestep_and_values(&script.velocity);
        let (energy_timestep, energy) = timestep_and_values(&script.energy);
        let (breathiness_timestep, breathiness) = timestep_and_values(&script.breathiness);
        let (voicing_timestep, voicing) = timestep_and_values(&script.voicing);
        let (tension_timestep, tension) = timestep_and_values(&script.tension);
        RawDiffSingerScript {
            offset: script.offset_ms / 1000.0,
            text: script.text.join(" "),
            ph_seq: script.ph_seq.join(" "),
            ph_num: join(&script.ph_num, i32::to_string),
            note_seq: join(&script.note_seq, |&tone| if tone <= 0 { "rest".into() } else { music_math::get_tone_name(tone) }),
            note_dur_seq: ph_dur.clone(),
            ph_dur,
            note_dur: join(&script.note_dur_ms, |&ms| format_ms_as_seconds(ms)),
            note_slur: join(&script.note_slur, i32::to_string),
            is_slur_seq: join(&script.ph_seq, |_| "0".into()),
            f0_seq: script.f0_seq.as_ref().map(|f0| join(f0, |&x| format_fixed(x, 1))),
            f0_timestep,
            input_type: "phoneme".into(),
            gender_timestep,
            gender,
            velocity_timestep,
            velocity,
            energy_timestep,
            energy,
            breathiness_timestep,
            breathiness,
            voicing_timestep,
            voicing,
            tension_timestep,
            tension,
        }
    }

    /// `Json.Serialize` with the default options: compact, fields in declaration order, `null`
    /// written for unset fields.
    fn write_json(&self, out: &mut String) {
        out.push_str("{\"offset\":");
        out.push_str(&format_shortest(self.offset));
        let fields: [(&str, Option<&str>); 24] = [
            ("text", Some(&self.text)),
            ("ph_seq", Some(&self.ph_seq)),
            ("ph_dur", Some(&self.ph_dur)),
            ("ph_num", Some(&self.ph_num)),
            ("note_seq", Some(&self.note_seq)),
            ("note_dur", Some(&self.note_dur)),
            ("note_dur_seq", Some(&self.note_dur_seq)),
            ("note_slur", Some(&self.note_slur)),
            ("is_slur_seq", Some(&self.is_slur_seq)),
            ("f0_seq", self.f0_seq.as_deref()),
            ("f0_timestep", Some(&self.f0_timestep)),
            ("input_type", Some(&self.input_type)),
            ("gender_timestep", self.gender_timestep.as_deref()),
            ("gender", self.gender.as_deref()),
            ("velocity_timestep", self.velocity_timestep.as_deref()),
            ("velocity", self.velocity.as_deref()),
            ("energy_timestep", self.energy_timestep.as_deref()),
            ("energy", self.energy.as_deref()),
            ("breathiness_timestep", self.breathiness_timestep.as_deref()),
            ("breathiness", self.breathiness.as_deref()),
            ("voicing_timestep", self.voicing_timestep.as_deref()),
            ("voicing", self.voicing.as_deref()),
            ("tension_timestep", self.tension_timestep.as_deref()),
            ("tension", self.tension.as_deref()),
        ];
        for (name, value) in fields {
            out.push_str(",\"");
            out.push_str(name);
            out.push_str("\":");
            match value {
                Some(value) => write_json_string(value, out),
                None => out.push_str("null"),
            }
        }
        out.push('}');
    }
}

pub fn serialize_scripts(scripts: &[RawDiffSingerScript]) -> String {
    let mut out = String::from("[");
    for (i, script) in scripts.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        script.write_json(&mut out);
    }
    out.push(']');
    out
}

/// Writes the part's phrases as a `.ds` file, UTF-8 without a byte order mark.
pub fn save_part(project: &UProject, part: &UVoicePart, file_path: &Path, options: &DsScriptExportOptions) -> anyhow::Result<()> {
    let scripts = phrases_from_part(project, &project.tracks[part.track_no], part)
        .iter()
        .map(|phrase| DiffSingerScript::new(phrase, options).map(|script| script.to_raw()))
        .collect::<anyhow::Result<Vec<_>>>()?;
    std::fs::write(file_path, serialize_scripts(&scripts))?;
    Ok(())
}

/// Every voice part has phrases and every phrase a rendered wav in `cache_dir`, whose name holds
/// the phrase hash. C# matches `*{hash:x16}*.wav`; Windows compares file names case-insensitively.
pub fn all_parts_rendered(project: &UProject, cache_dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return false;
    };
    let wav_names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_lowercase())
        .filter(|name| name.ends_with(".wav"))
        .collect();
    project.parts.iter().filter_map(|part| part.as_voice()).all(|part| {
        let phrases = phrases_from_part(project, &project.tracks[part.track_no], part);
        !phrases.is_empty()
            && phrases.iter().all(|phrase| {
                let hash = format!("{:016x}", phrase.hash);
                wav_names.iter().any(|name| name.contains(&hash))
            })
    })
}

/// `System.Text.Json` with `JavaScriptEncoder.UnsafeRelaxedJsonEscaping`: quotes, backslashes and
/// control characters are escaped, and characters outside the BMP are always written as escaped
/// surrogate pairs.
fn write_json_string(value: &str, out: &mut String) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c.is_control() || c == '\u{2028}' || c == '\u{2029}' || (c as u32) > 0xFFFF => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04X}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// .NET's general layout of `digits` (no trailing zeros) times 10^`exponent`, scientific from
/// 1E+`max_fixed_exponent` up and from 1E-05 down.
fn general_layout(negative: bool, digits: &str, exponent: i32, max_fixed_exponent: i32) -> String {
    let sign = if negative { "-" } else { "" };
    if exponent >= max_fixed_exponent || exponent <= -5 {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        return format!("{sign}{first}{fraction}E{exponent_sign}{:02}", exponent.abs());
    }
    if exponent < 0 {
        return format!("{sign}0.{}{digits}", "0".repeat((-exponent - 1) as usize));
    }
    let integer_len = exponent as usize + 1;
    if digits.len() <= integer_len {
        format!("{sign}{digits}{}", "0".repeat(integer_len - digits.len()))
    } else {
        format!("{sign}{}.{}", &digits[..integer_len], &digits[integer_len..])
    }
}

/// Splits Rust's `{:e}` text into its digits and exponent.
fn scientific_parts(scientific: &str) -> (String, i32) {
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    (mantissa.chars().filter(char::is_ascii_digit).collect(), exponent.parse().unwrap())
}

/// Adds one unit in the last digit of a decimal number text.
fn increment_last_digit(number: &str) -> String {
    let mut bytes = number.as_bytes().to_vec();
    for i in (0..bytes.len()).rev() {
        match bytes[i] {
            b'.' => continue,
            b'9' => bytes[i] = b'0',
            digit => {
                bytes[i] = digit + 1;
                return String::from_utf8(bytes).unwrap();
            }
        }
    }
    format!("1{}", String::from_utf8(bytes).unwrap())
}

/// Whether the digits after the `kept`-th one are exactly "5000…". Rust rounds such midpoints to
/// even, .NET away from zero.
fn is_exact_midpoint(exact_digits: &str, kept: usize) -> bool {
    let rest = &exact_digits.as_bytes()[kept..];
    rest.first() == Some(&b'5') && rest[1..].iter().all(|&b| b == b'0')
}

/// `ToString("F{decimals}", InvariantCulture)`.
fn format_fixed(value: f64, decimals: usize) -> String {
    let rounded = format!("{value:.decimals$}");
    let one_more = format!("{:.*}", decimals + 1, value.abs());
    if !one_more.ends_with('5') {
        return rounded;
    }
    let exact = format!("{:.1100}", value.abs());
    let point = exact.find('.').unwrap();
    if !is_exact_midpoint(&exact[point + 1..], decimals) {
        return rounded;
    }
    let truncated = if decimals == 0 { &exact[..point] } else { &exact[..point + 1 + decimals] };
    let sign = if value.is_sign_negative() { "-" } else { "" };
    format!("{sign}{}", increment_last_digit(truncated))
}

/// `ToString("G9", InvariantCulture)`: at most 9 significant digits.
fn format_g9(value: f64) -> String {
    const PRECISION: usize = 9;
    let negative = value.is_sign_negative();
    if value == 0.0 {
        return if negative { "-0".into() } else { "0".into() };
    }
    let (mut digits, mut exponent) = scientific_parts(&format!("{:.*e}", PRECISION - 1, value.abs()));
    let (one_more, _) = scientific_parts(&format!("{:.*e}", PRECISION, value.abs()));
    if one_more.ends_with('5') {
        let (exact, exact_exponent) = scientific_parts(&format!("{:.1100e}", value.abs()));
        if is_exact_midpoint(&exact, PRECISION) {
            digits = increment_last_digit(&exact[..PRECISION]);
            exponent = exact_exponent;
            if digits.len() > PRECISION {
                digits.truncate(PRECISION);
                exponent += 1;
            }
        }
    }
    general_layout(negative, digits.trim_end_matches('0'), exponent, PRECISION as i32)
}

/// `double.ToString()` as `System.Text.Json` writes numbers: the shortest round-trip digits.
fn format_shortest(value: f64) -> String {
    let negative = value.is_sign_negative();
    if value == 0.0 {
        return if negative { "-0".into() } else { "0".into() };
    }
    let (digits, exponent) = scientific_parts(&format!("{:e}", value.abs()));
    general_layout(negative, &digits, exponent, 15)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone(position: i32, position_ms: f64, end_ms: f64) -> Arc<RenderPhone> {
        Arc::new(RenderPhone {
            position,
            duration: 0,
            end: 0,
            leading: 0,
            position_ms,
            duration_ms: end_ms - position_ms,
            end_ms,
            leading_ms: 0.0,
            phoneme: String::new(),
            tone: 60,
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

    #[test]
    fn ph_num_counts_phonemes_from_each_note_start_with_head_and_tail() {
        let phones = [phone(-60, 0.0, 60.0), phone(0, 60.0, 500.0), phone(476, 500.0, 560.0), phone(480, 560.0, 1000.0)];

        let ph_num = count_ph_num(&phones, &[0, 480]);

        assert_eq!(ph_num, vec![2, 1, 2, 1]);
    }

    #[test]
    fn ph_num_gives_a_gap_sp_to_the_note_before_it() {
        let phones = [phone(0, 0.0, 400.0), phone(480, 500.0, 1000.0)];

        let ph_num = count_ph_num(&phones, &[0, 480]);

        assert_eq!(ph_num, vec![1, 2, 1, 1]);
    }

    #[test]
    fn g9_keeps_nine_significant_digits_without_trailing_zeros() {
        assert_eq!(format_g9(0.5), "0.5");
        assert_eq!(format_g9(0.0116099773), "0.0116099773");
        assert_eq!(format_g9(1000.0 * 512.0 / 44100.0 / 1000.0), "0.0116099773");
        assert_eq!(format_g9(1.0 / 3.0), "0.333333333");
        assert_eq!(format_g9(2.0 / 3.0), "0.666666667");
        assert_eq!(format_g9(12.0), "12");
        assert_eq!(format_g9(-0.25), "-0.25");
        assert_eq!(format_g9(0.0), "0");
    }

    #[test]
    fn g9_switches_to_scientific_below_1e_minus_4_and_from_1e9() {
        assert_eq!(format_g9(0.0001), "0.0001");
        assert_eq!(format_g9(0.00001), "1E-05");
        assert_eq!(format_g9(0.000012345), "1.2345E-05");
        assert_eq!(format_g9(123456789.0), "123456789");
        assert_eq!(format_g9(1234567890.0), "1.23456789E+09");
    }

    #[test]
    fn g9_rounds_exact_midpoints_away_from_zero() {
        assert_eq!(format_g9(0.00006103515625), "6.10351563E-05");
    }

    #[test]
    fn fixed_rounds_exact_midpoints_away_from_zero() {
        assert_eq!(format_fixed(0.0625, 3), "0.063");
        assert_eq!(format_fixed(12.25, 1), "12.3");
        assert_eq!(format_fixed(-0.0625, 3), "-0.063");
        assert_eq!(format_fixed(9.9995, 3), "9.999");
        assert_eq!(format_fixed(261.6255653, 1), "261.6");
        assert_eq!(format_fixed(1.0, 3), "1.000");
    }

    #[test]
    fn shortest_matches_double_to_string() {
        assert_eq!(format_shortest(-0.04), "-0.04");
        assert_eq!(format_shortest(1.5), "1.5");
        assert_eq!(format_shortest(0.0), "0");
        assert_eq!(format_shortest(0.000001), "1E-06");
        assert_eq!(format_shortest(1e15), "1E+15");
    }

    #[test]
    fn json_strings_escape_like_unsafe_relaxed_encoding() {
        let mut out = String::new();

        write_json_string("あ \"<a>\" \\ + \n\u{1}😀", &mut out);

        assert_eq!(out, "\"あ \\\"<a>\\\" \\\\ + \\n\\u0001\\uD83D\\uDE00\"");
    }

    fn sample_script() -> DiffSingerScript {
        DiffSingerScript {
            offset_ms: -80.0,
            text: vec!["SP".into(), "la".into(), "SP".into()],
            ph_seq: vec!["SP".into(), "l".into(), "a".into(), "SP".into()],
            ph_dur_ms: vec![80.0, 50.0, 450.0, 80.0],
            ph_num: vec![2, 1, 1],
            note_seq: vec![0, 60, 0],
            note_dur_ms: vec![130.0, 450.0, 80.0],
            note_slur: vec![0, 0, 0],
            f0_seq: Some(vec![261.6255653, 440.0]),
            frame_ms: 10.0,
            gender: None,
            velocity: Some(vec![1.0, 0.5]),
            energy: None,
            breathiness: None,
            voicing: None,
            tension: None,
        }
    }

    #[test]
    fn raw_script_joins_arrays_with_dotnet_number_formats() {
        let raw = sample_script().to_raw();

        assert_eq!(raw.offset, -0.08);
        assert_eq!(raw.ph_dur, "0.08 0.05 0.45 0.08");
        assert_eq!(raw.note_dur_seq, "0.08 0.05 0.45 0.08");
        assert_eq!(raw.note_seq, "rest C4 rest");
        assert_eq!(raw.note_dur, "0.13 0.45 0.08");
        assert_eq!(raw.is_slur_seq, "0 0 0 0");
        assert_eq!(raw.f0_seq.as_deref(), Some("261.6 440.0"));
        assert_eq!(raw.f0_timestep, "0.01");
        assert_eq!(raw.velocity_timestep.as_deref(), Some("0.01"));
        assert_eq!(raw.velocity.as_deref(), Some("1.000 0.500"));
        assert_eq!(raw.gender_timestep, None);
    }

    #[test]
    fn scripts_serialize_compactly_in_field_order_with_nulls() {
        let raw = sample_script().to_raw();

        let json = serialize_scripts(&[raw]);

        assert_eq!(
            json,
            "[{\"offset\":-0.08,\"text\":\"SP la SP\",\"ph_seq\":\"SP l a SP\",\"ph_dur\":\"0.08 0.05 0.45 0.08\",\
             \"ph_num\":\"2 1 1\",\"note_seq\":\"rest C4 rest\",\"note_dur\":\"0.13 0.45 0.08\",\
             \"note_dur_seq\":\"0.08 0.05 0.45 0.08\",\"note_slur\":\"0 0 0\",\"is_slur_seq\":\"0 0 0 0\",\
             \"f0_seq\":\"261.6 440.0\",\"f0_timestep\":\"0.01\",\"input_type\":\"phoneme\",\
             \"gender_timestep\":null,\"gender\":null,\"velocity_timestep\":\"0.01\",\"velocity\":\"1.000 0.500\",\
             \"energy_timestep\":null,\"energy\":null,\"breathiness_timestep\":null,\"breathiness\":null,\
             \"voicing_timestep\":null,\"voicing\":null,\"tension_timestep\":null,\"tension\":null}]"
        );
        assert_eq!(serialize_scripts(&[]), "[]");
    }
}
