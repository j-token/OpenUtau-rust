//! `DiffSingerUtils.cs`: the frame layout of a phrase (padded phone segments, note timeline, word
//! divisions) and the curve sampling every DiffSinger model input is built from.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{bail, Context};
use indexmap::IndexMap;
use openutau_core::ustx::abbr;
use openutau_render::{RenderNote, RenderPhrase};

pub const VELC: &str = "velc";
pub const ENE: &str = "ene";
pub const PEXP: &str = "pexp";
pub const VOICE_COLOR_HEADER: &str = "cl";
pub const HEAD_FRAMES: usize = 8;
pub const TAIL_FRAMES: usize = 8;

/// `VarianceDeltaFunctions`: how a user curve offsets a predicted variance curve.
pub fn variance_delta(abbr: &str, predicted: f32, user: f32) -> f32 {
    match abbr {
        ENE | abbr::BREC => predicted + user * 12.0 / 100.0,
        abbr::VOIC => predicted + (user - 100.0) * 12.0 / 100.0,
        abbr::TENC => predicted + user / 20.0,
        _ => panic!("no variance delta for \"{abbr}\""),
    }
}

/// Applies the user delta and clamps to the range the acoustic model expects. Shared by the
/// renderer and the .ds export so the export matches what the model is fed.
pub fn apply_variance_delta(abbr: &str, predicted: f32, user: f32) -> f32 {
    let value = variance_delta(abbr, predicted, user);
    match abbr {
        ENE | abbr::BREC | abbr::VOIC => value.clamp(-96.0, 0.0),
        abbr::TENC => value.clamp(-10.0, 10.0),
        _ => value,
    }
}

/// `(float)(frameMs * headFrames)`.
pub fn head_ms(frame_ms: f64) -> f32 {
    (frame_ms * HEAD_FRAMES as f64) as f32
}

pub fn tail_ms(frame_ms: f64) -> f32 {
    (frame_ms * TAIL_FRAMES as f64) as f32
}

pub fn durations_ms_to_frames(durations_ms: impl IntoIterator<Item = f64>, frame_ms: f64) -> anyhow::Result<Vec<i32>> {
    let mut frames = Vec::new();
    let mut accumulated_ms = 0.0;
    let mut previous_frame = 0;
    for duration_ms in durations_ms {
        if duration_ms < 0.0 {
            bail!("Negative DiffSinger duration: {duration_ms} ms.");
        }
        accumulated_ms += duration_ms;
        let frame = (accumulated_ms / frame_ms + 0.5).round_ties_even() as i32;
        frames.push(frame - previous_frame);
        previous_frame = frame;
    }
    Ok(frames)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub phoneme: String,
    pub duration_ms: f64,
    /// Index into the phrase's phones; `None` for the padding and gap "SP"s.
    pub phone_index: Option<usize>,
}

impl Segment {
    fn silence(duration_ms: f64) -> Segment {
        Segment { phoneme: "SP".into(), duration_ms, phone_index: None }
    }
}

/// Model segments of a phrase: head "SP", the phonemes with an "SP" for every gap between them
/// (merged phrases can bridge gaps), and tail "SP".
pub fn padded_segments(phrase: &RenderPhrase, frame_ms: f64, head_frames: usize, tail_frames: usize) -> Vec<Segment> {
    let mut segments = vec![Segment::silence(head_frames as f64 * frame_ms)];
    for (i, phone) in phrase.phones.iter().enumerate() {
        if i > 0 {
            let gap_ms = phone.position_ms - phrase.phones[i - 1].end_ms;
            if gap_ms > 0.0 {
                segments.push(Segment::silence(gap_ms));
            }
        }
        segments.push(Segment { phoneme: phone.phoneme.clone(), duration_ms: phone.duration_ms, phone_index: Some(i) });
    }
    segments.push(Segment::silence(tail_frames as f64 * frame_ms));
    segments
}

pub fn padded_phone_durations(phrase: &RenderPhrase, frame_ms: f64, head_frames: usize, tail_frames: usize) -> anyhow::Result<Vec<i32>> {
    durations_ms_to_frames(padded_segments(phrase, frame_ms, head_frames, tail_frames).iter().map(|s| s.duration_ms), frame_ms)
}

/// The score notes the pitch predictor and the script export cover: notes with at least one
/// phoneme, plus the extension notes that continue one of them. A note without phonemes (an error
/// note, a note the phonemizer skipped, a context note of the previous phrase) owns no frames, so
/// giving it a duration would push every following note later than its phonemes.
pub fn notes_for_pitch(phrase: &RenderPhrase) -> Vec<&RenderNote> {
    let with_phonemes: HashSet<usize> = phrase.phones.iter().filter_map(|phone| phone.note_index).collect();
    // UVoicePart validation resolves `extends` to the root of the chain, so one level is enough.
    phrase
        .notes
        .iter()
        .filter(|note| with_phonemes.contains(&note.note_index) || note.extends.is_some_and(|root| with_phonemes.contains(&root)))
        .collect()
}

/// The pitch predictor's note timeline for the padded frame layout from `start_ms`.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteTimeline {
    pub note_dur: Vec<i32>,
    pub note_midi: Vec<f32>,
    pub note_rest: Vec<bool>,
    /// The index into `phrase.notes` each entry follows, for the retake frame mask; -1 for none.
    pub padded_to_real_note_index: Vec<i32>,
}

pub fn padded_note_timeline(
    phrase: &RenderPhrase,
    start_ms: f64,
    frame_ms: f64,
    total_frames: i32,
    is_vowel: impl Fn(&str) -> bool,
) -> anyhow::Result<NoteTimeline> {
    let included = notes_for_pitch(phrase);
    let (Some(first), Some(last)) = (included.first(), included.last()) else {
        bail!("DiffSinger pitch prediction requires at least one note.");
    };
    let phrase_index_of = |note: &RenderNote| phrase.notes.iter().position(|n| std::ptr::eq(n, note)).unwrap() as i32;

    let mut note_dur_ms = Vec::new();
    let mut note_midi = Vec::new();
    let mut note_rest: Vec<bool> = Vec::new();
    let mut padded_to_real = Vec::new();
    // When the first note starts before the frame origin, only its frames from `start_ms` belong
    // to the layout; that overlap is trimmed from the note instead of being counted twice.
    let first_note_start_ms = first.position_ms;
    let first_note_overlap_ms = (start_ms - first_note_start_ms).max(0.0);
    note_dur_ms.push((first_note_start_ms - start_ms).max(0.0));
    note_midi.push(first.adjusted_tone);
    note_rest.push(true);
    padded_to_real.push(phrase_index_of(first));
    let mut prev_note_end_ms = first_note_start_ms;
    let mut prev_real_index = -1;
    for (k, note) in included.iter().enumerate() {
        let real_index = phrase_index_of(note);
        let gap_ms = note.position_ms - prev_note_end_ms;
        if gap_ms > 0.0 {
            note_dur_ms.push(gap_ms);
            note_midi.push(note.adjusted_tone);
            note_rest.push(true);
            padded_to_real.push(prev_real_index);
        }
        let note_ms = if k == 0 { (note.duration_ms - first_note_overlap_ms).max(0.0) } else { note.duration_ms };
        note_dur_ms.push(note_ms);
        note_midi.push(note.adjusted_tone);
        padded_to_real.push(real_index);
        if note.lyric.starts_with('+') {
            note_rest.push(*note_rest.last().unwrap());
        } else {
            let phones = phrase
                .phones
                .iter()
                .skip_while(|ph| ph.end <= note.position + 1)
                .take_while(|ph| ph.position < note.end - 1);
            let mut is_rest = true;
            for phone in phones {
                is_rest &= phone.phoneme == "AP" || phone.phoneme == "SP" || !is_vowel(&phone.phoneme);
            }
            note_rest.push(is_rest);
        }
        prev_note_end_ms = note.position_ms + note.duration_ms;
        prev_real_index = real_index;
    }
    note_dur_ms.push(tail_ms(frame_ms) as f64);
    note_midi.push(last.adjusted_tone);
    note_rest.push(true);
    padded_to_real.push(prev_real_index);

    fill_rest_tones(&note_rest, &mut note_midi);
    let note_dur = fit_duration_sum(durations_ms_to_frames(note_dur_ms, frame_ms)?, total_frames)?;
    Ok(NoteTimeline { note_dur, note_midi, note_rest, padded_to_real_note_index: padded_to_real })
}

/// Gives every group of rest notes the tone of the nearest non-rest note; with no such note, 60.
fn fill_rest_tones(note_rest: &[bool], note_midi: &mut [f32]) {
    if note_rest.iter().all(|&rest| rest) {
        note_midi.fill(60.0);
        return;
    }
    let mut rest_groups = Vec::new();
    let mut i = 0;
    while i < note_rest.len() {
        if note_rest[i] {
            let mut j = i + 1;
            while j < note_rest.len() && note_rest[j] {
                j += 1;
            }
            rest_groups.push((i, j));
            i = j;
        }
        i += 1;
    }
    let count = note_rest.len();
    for (start, end) in rest_groups {
        if start == 0 {
            let tone = note_midi[end];
            note_midi[..end].fill(tone);
        } else if end == count {
            let tone = note_midi[start - 1];
            note_midi[start..].fill(tone);
        } else {
            let mid = (start + end + 1) / 2;
            let before = note_midi[start - 1];
            let after = note_midi[end];
            note_midi[start..mid].fill(before);
            note_midi[mid..end].fill(after);
        }
    }
}

/// The note arrays of the .ds export (`note_seq`, `note_dur` in ms, `note_slur`) for the same notes
/// as the pitch predictor, from the script offset.
pub fn script_note_timeline(phrase: &RenderPhrase, head_ms: f64, tail_ms: f64) -> anyhow::Result<(Vec<i32>, Vec<f64>, Vec<i32>)> {
    let notes = notes_for_pitch(phrase);
    let Some(first) = notes.first() else {
        bail!("DiffSinger script export requires at least one note.");
    };
    let offset_ms = phrase.phones[0].position_ms - head_ms;
    let mut note_seq = vec![0];
    let mut note_dur_ms = vec![(first.position_ms - offset_ms).max(0.0)];
    let mut note_slur = vec![0];
    let first_note_overlap_ms = (offset_ms - first.position_ms).max(0.0);
    let mut prev_note_end_ms = first.position_ms;
    for (k, note) in notes.iter().enumerate() {
        let gap_ms = note.position_ms - prev_note_end_ms;
        if gap_ms > 0.0 {
            note_seq.push(0);
            note_dur_ms.push(gap_ms);
            note_slur.push(0);
        }
        let note_ms = if k == 0 { (note.duration_ms - first_note_overlap_ms).max(0.0) } else { note.duration_ms };
        note_seq.push(if note.lyric == "SP" || note.lyric == "AP" { 0 } else { note.tone });
        note_dur_ms.push(note_ms);
        note_slur.push(i32::from(note.lyric.starts_with('+')));
        prev_note_end_ms = note.position_ms + note.duration_ms;
    }
    note_seq.push(0);
    note_dur_ms.push(tail_ms);
    note_slur.push(0);
    Ok((note_seq, note_dur_ms, note_slur))
}

pub fn padded_language_ids(
    phrase: &RenderPhrase,
    frame_ms: f64,
    head_frames: usize,
    tail_frames: usize,
    language_id_of: impl Fn(&str) -> i64,
) -> Vec<i64> {
    padded_segments(phrase, frame_ms, head_frames, tail_frames)
        .iter()
        .map(|s| s.phone_index.map_or(0, |i| language_id_of(&phrase.phones[i].phoneme)))
        .collect()
}

pub fn padded_word_div_and_dur(
    phrase: &RenderPhrase,
    ph_dur: &[i32],
    is_vowel: impl Fn(&str) -> bool,
    frame_ms: f64,
    head_frames: usize,
    tail_frames: usize,
) -> anyhow::Result<(Vec<i64>, Vec<i64>)> {
    word_div_and_dur(&padded_segments(phrase, frame_ms, head_frames, tail_frames), ph_dur, is_vowel)
}

pub fn word_div_and_dur(segments: &[Segment], ph_dur: &[i32], is_vowel: impl Fn(&str) -> bool) -> anyhow::Result<(Vec<i64>, Vec<i64>)> {
    if segments.is_empty() {
        bail!("DiffSinger word mode requires at least one phoneme.");
    }
    if ph_dur.len() != segments.len() {
        bail!("DiffSinger word mode duration length mismatch: {} durations for {} padded tokens.", ph_dur.len(), segments.len());
    }
    let mut vowel_ids: Vec<usize> =
        (0..segments.len()).filter(|&i| segments[i].phone_index.is_some() && is_vowel(&segments[i].phoneme)).collect();
    if vowel_ids.is_empty() {
        // The last real phoneme; the tail "SP" is the last segment.
        vowel_ids = vec![segments.len().saturating_sub(2)];
    }

    // Vowel indexes count the head "SP", hence no +1 on the first word. The tail "SP" is a word of
    // its own in the .ds format, not merged into the last vowel group.
    let tail_index = segments.len() - 1;
    let mut word_div = vec![vowel_ids[0] as i64];
    word_div.extend(vowel_ids.windows(2).map(|pair| (pair[1] - pair[0]) as i64));
    word_div.push(tail_index as i64 - *vowel_ids.last().unwrap() as i64);
    word_div.push(1);

    if word_div.iter().any(|&d| d <= 0) {
        bail!("DiffSinger word mode generated an empty word division.");
    }
    let division_sum: i64 = word_div.iter().sum();
    if division_sum != ph_dur.len() as i64 {
        bail!("DiffSinger word mode division mismatch: word_div sums to {division_sum} for {} padded tokens.", ph_dur.len());
    }

    let mut word_dur = Vec::with_capacity(word_div.len());
    let mut offset = 0;
    for &length in &word_div {
        let length = length as usize;
        word_dur.push(ph_dur[offset..offset + length].iter().map(|&d| d as i64).sum::<i64>());
        offset += length;
    }
    Ok((word_div, word_dur))
}

/// Moves the difference to `total_frames` onto the last duration, borrowing from the ones before
/// it when the last would become negative.
pub fn fit_duration_sum(durations: Vec<i32>, total_frames: i32) -> anyhow::Result<Vec<i32>> {
    let mut result = durations;
    let Some(last) = result.len().checked_sub(1) else {
        return Ok(result);
    };
    let delta = total_frames - result.iter().sum::<i32>();
    result[last] += delta;
    if result[last] < 0 {
        let mut deficit = -result[last];
        result[last] = 0;
        for i in (0..last).rev() {
            if deficit <= 0 {
                break;
            }
            let take = result[i].min(deficit);
            result[i] -= take;
            deficit -= take;
        }
        if deficit > 0 {
            bail!("Cannot fit DiffSinger durations to {total_frames} frames.");
        }
    }
    Ok(result)
}

/// Samples a 5-tick phrase curve on the model frames, linearly interpolated; without a curve every
/// frame gets `default_value`.
#[allow(clippy::too_many_arguments)]
pub fn sample_curve(
    phrase: &RenderPhrase,
    curve: Option<&[f32]>,
    default_value: f64,
    frame_ms: f64,
    length: usize,
    head_frames: usize,
    _tail_frames: usize,
    convert: impl Fn(f64) -> f64,
) -> Vec<f64> {
    const INTERVAL: f64 = 5.0;
    let curve = match curve {
        Some(curve) if !curve.is_empty() => curve,
        _ => return vec![default_value; length],
    };
    let start_ms = phrase.position_ms - head_frames as f64 * frame_ms;
    let start_tick = phrase.position - phrase.leading;
    (0..length)
        .map(|i| {
            let pos_ms = start_ms + i as f64 * frame_ms;
            let ticks = phrase.time_axis.ms_pos_to_tick_pos(pos_ms) - start_tick;
            let index = ticks as f64 / INTERVAL;
            if index <= 0.0 {
                convert(curve[0] as f64)
            } else if index >= (curve.len() - 1) as f64 {
                convert(curve[curve.len() - 1] as f64)
            } else {
                let index0 = index.floor() as usize;
                let index1 = index0 + 1;
                let value = curve[index0] as f64 + (curve[index1] - curve[index0]) as f64 * (index - index0 as f64);
                convert(value)
            }
        })
        .collect()
}

pub fn to_f32(values: Vec<f64>) -> Vec<f32> {
    values.into_iter().map(|v| v as f32).collect()
}

/// `MusicMath.Linear` in single precision.
pub fn linear_f(x0: f32, x1: f32, y0: f32, y1: f32, x: f32) -> f32 {
    const EPSILON: f32 = 0.001;
    if x1 - x0 < EPSILON {
        return y1;
    }
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// Stretches a curve to `length` points, keeping both ends.
pub fn resample_curve(curve: &[f32], length: usize) -> Option<Vec<f32>> {
    if curve.is_empty() {
        return None;
    }
    if length == curve.len() {
        return Some(curve.to_vec());
    }
    if length == 1 {
        return Some(vec![curve[0]]);
    }
    let result = (0..length)
        .map(|i| {
            let x = i as f32 / (length - 1) as f32 * (curve.len() - 1) as f32;
            let x0 = x as usize;
            let x1 = (x0 + 1).min(curve.len() - 1);
            linear_f(x0 as f32, x1 as f32, curve[x0], curve[x1], x)
        })
        .collect();
    Some(result)
}

/// Resamples a curve of another frame rate (the variance model's hop size can differ from the
/// acoustic model's), with the head and tail padding resampled separately from the body.
#[allow(clippy::too_many_arguments)]
pub fn resample_padded_curve(
    curve: &[f32],
    length: usize,
    source_head_frames: usize,
    source_tail_frames: usize,
    target_head_frames: usize,
    target_tail_frames: usize,
    source_frame_ms: f32,
    target_frame_ms: f32,
) -> Option<Vec<f32>> {
    if curve.is_empty() {
        return None;
    }
    if length == curve.len()
        && source_head_frames == target_head_frames
        && source_tail_frames == target_tail_frames
        && (source_frame_ms - target_frame_ms).abs() < 0.001
    {
        return Some(curve.to_vec());
    }
    let source_body = curve.len() as i64 - source_head_frames as i64 - source_tail_frames as i64;
    let target_body = length as i64 - target_head_frames as i64 - target_tail_frames as i64;
    if source_body < 0 || target_body < 0 {
        return resample_curve_frames(curve, length, source_frame_ms, target_frame_ms);
    }
    let (source_body, target_body) = (source_body as usize, target_body as usize);

    let mut result = vec![0f32; length];
    let mut copy_segment = |source_start: usize, source_length: usize, target_start: usize, target_length: usize| {
        if target_length == 0 {
            return;
        }
        let target = &mut result[target_start..target_start + target_length];
        if source_length == 0 {
            target.fill(0.0);
            return;
        }
        let segment = &curve[source_start..source_start + source_length];
        let resampled = resample_curve_frames(segment, target_length, source_frame_ms, target_frame_ms).unwrap();
        target.copy_from_slice(&resampled[..target_length]);
    };
    copy_segment(0, source_head_frames, 0, target_head_frames);
    copy_segment(source_head_frames, source_body, target_head_frames, target_body);
    copy_segment(curve.len() - source_tail_frames, source_tail_frames, length - target_tail_frames, target_tail_frames);
    Some(result)
}

/// Resamples by frame time: target frame `i` reads the source at `i * target / source` frames.
pub fn resample_curve_frames(curve: &[f32], length: usize, source_frame_ms: f32, target_frame_ms: f32) -> Option<Vec<f32>> {
    if curve.is_empty() {
        return None;
    }
    if length == curve.len() && (source_frame_ms - target_frame_ms).abs() < 0.001 {
        return Some(curve.to_vec());
    }
    if length == 1 || curve.len() == 1 || source_frame_ms <= 0.0 || target_frame_ms <= 0.0 {
        return resample_curve(curve, length);
    }
    let last = curve.len() - 1;
    let result = (0..length)
        .map(|i| {
            let x = i as f32 * target_frame_ms / source_frame_ms;
            if x <= 0.0 {
                curve[0]
            } else if x >= last as f32 {
                curve[last]
            } else {
                let x0 = x.floor() as usize;
                let x1 = x0 + 1;
                linear_f(x0 as f32, x1 as f32, curve[x0], curve[x1], x)
            }
        })
        .collect();
    Some(result)
}

/// A phoneme vocabulary: `.json` maps phonemes to tokens, any other file lists one per line.
pub fn load_phonemes(path: &Path) -> anyhow::Result<IndexMap<String, i64>> {
    let is_json = path.extension().is_some_and(|ext| ext.to_string_lossy().to_lowercase() == "json");
    let text = read_utf8(path)?;
    if is_json {
        return serde_json::from_str(&text).with_context(|| format!("Failed to parse {}", path.display()));
    }
    let mut tokens = IndexMap::new();
    for (i, line) in read_all_lines(&text).into_iter().enumerate() {
        tokens.insert(line.to_string(), i as i64);
    }
    Ok(tokens)
}

pub fn load_language_ids(path: &Path) -> anyhow::Result<HashMap<String, i64>> {
    let text = read_utf8(path)?;
    serde_json::from_str(&text).with_context(|| format!("Failed to parse {}", path.display()))
}

/// The language prefix of a phoneme such as `ja/a`; empty without one.
pub fn phoneme_language(phoneme: &str) -> &str {
    match phoneme.split_once('/') {
        Some((language, _)) => language,
        None => "",
    }
}

/// `File.ReadAllText(path, Encoding.UTF8)`: a UTF-8 byte order mark is dropped.
pub fn read_utf8(path: &Path) -> anyhow::Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("Could not find file '{}'.", path.display()))?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// `File.ReadAllLines`: lines end at "\r\n", "\n" or "\r", and a final line break adds no line.
pub fn read_all_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find(['\r', '\n']) {
            Some(end) => {
                lines.push(&rest[..end]);
                let break_len = if rest[end..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[end + break_len..];
            }
            None => {
                lines.push(rest);
                rest = "";
            }
        }
    }
    lines
}

/// `cl01` is the voice color curve of subbank 0. C# `int.TryParse` also takes signs and spaces.
pub fn voice_color_subbank(abbr: &str) -> Option<i32> {
    let number = abbr.strip_prefix(VOICE_COLOR_HEADER)?;
    number.trim().parse::<i32>().ok().map(|n| n - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(phoneme: &str, phone_index: Option<usize>) -> Segment {
        Segment { phoneme: phoneme.into(), duration_ms: 0.0, phone_index }
    }

    fn is_vowel(phoneme: &str) -> bool {
        matches!(phoneme, "a" | "i" | "ir")
    }

    #[test]
    fn tail_sp_is_a_separate_word() {
        let segments = [
            segment("SP", None),
            segment("sh", Some(0)),
            segment("ir", Some(1)),
            segment("n", Some(2)),
            segment("i", Some(3)),
            segment("SP", None),
        ];

        let (word_div, word_dur) = word_div_and_dur(&segments, &[8, 4, 5, 4, 4, 8], is_vowel).unwrap();

        assert_eq!(word_div, vec![2, 2, 1, 1]);
        assert_eq!(word_dur, vec![12, 9, 4, 8]);
    }

    #[test]
    fn no_vowel_falls_back_to_the_last_real_phoneme() {
        let segments = [segment("SP", None), segment("k", Some(0)), segment("SP", None)];

        let (word_div, word_dur) = word_div_and_dur(&segments, &[8, 5, 8], is_vowel).unwrap();

        assert_eq!(word_div, vec![1, 1, 1]);
        assert_eq!(word_dur, vec![8, 5, 8]);
    }

    #[test]
    fn note_budgets_use_cumulative_rounding() {
        let frame_ms = 1000.0 * 512.0 / 44100.0;

        assert_eq!(durations_ms_to_frames([100.0, 100.0], frame_ms).unwrap(), vec![9, 9]);
    }

    #[test]
    fn negative_durations_are_rejected() {
        assert!(durations_ms_to_frames([10.0, -1.0], 10.0).is_err());
    }

    #[test]
    fn energy_and_breathiness_clamp_to_the_acoustic_range() {
        assert_eq!(apply_variance_delta(ENE, 0.0, 100.0), 0.0);
        assert_eq!(apply_variance_delta(ENE, -90.0, -100.0), -96.0);
        assert_eq!(apply_variance_delta(abbr::BREC, 0.0, 100.0), 0.0);
        assert_eq!(apply_variance_delta(abbr::BREC, -90.0, -100.0), -96.0);
    }

    #[test]
    fn voicing_uses_the_hundred_baseline() {
        assert_eq!(apply_variance_delta(abbr::VOIC, -50.0, 100.0), -50.0);
        assert_eq!(apply_variance_delta(abbr::VOIC, -90.0, 0.0), -96.0);
    }

    #[test]
    fn tension_clamps_to_plus_minus_ten() {
        assert_eq!(apply_variance_delta(abbr::TENC, 8.0, 100.0), 10.0);
        assert_eq!(apply_variance_delta(abbr::TENC, -8.0, -100.0), -10.0);
    }

    #[test]
    fn fitting_moves_the_difference_onto_the_last_duration() {
        assert_eq!(fit_duration_sum(vec![8, 50, 8], 70).unwrap(), vec![8, 50, 12]);
        assert_eq!(fit_duration_sum(vec![8, 50, 3], 55).unwrap(), vec![8, 47, 0]);
        assert_eq!(fit_duration_sum(vec![], 5).unwrap(), Vec::<i32>::new());
        assert!(fit_duration_sum(vec![1, 1], -1).is_err());
    }

    #[test]
    fn rest_groups_take_the_nearest_sung_tones() {
        let rest = [true, false, true, true, true, false, true];
        let mut midi = [0.0, 62.0, 0.0, 0.0, 0.0, 65.0, 0.0];

        fill_rest_tones(&rest, &mut midi);

        assert_eq!(midi, [62.0, 62.0, 62.0, 62.0, 65.0, 65.0, 65.0]);
    }

    #[test]
    fn all_rest_notes_sing_middle_c() {
        let mut midi = [61.0, 64.0];

        fill_rest_tones(&[true, true], &mut midi);

        assert_eq!(midi, [60.0, 60.0]);
    }

    #[test]
    fn phonemes_load_from_lines_or_json() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("phonemes.txt");
        let json = dir.path().join("phonemes.JSON");
        std::fs::write(&txt, "\u{feff}SP\r\nAP\na\nSP\n").unwrap();
        std::fs::write(&json, r#"{"SP": 0, "b": 5, "a": 2}"#).unwrap();

        let from_lines = load_phonemes(&txt).unwrap();
        let from_json = load_phonemes(&json).unwrap();

        assert_eq!(from_lines.iter().map(|(k, &v)| (k.as_str(), v)).collect::<Vec<_>>(), vec![("SP", 3), ("AP", 1), ("a", 2)]);
        assert_eq!(from_json.keys().cloned().collect::<Vec<_>>(), vec!["SP", "b", "a"]);
        assert_eq!(from_json["b"], 5);
    }

    #[test]
    fn phoneme_language_is_the_prefix_before_the_slash() {
        assert_eq!(phoneme_language("ja/a"), "ja");
        assert_eq!(phoneme_language("zh/x/y"), "zh");
        assert_eq!(phoneme_language("SP"), "");
    }

    #[test]
    fn voice_color_curves_number_subbanks_from_one() {
        assert_eq!(voice_color_subbank("cl01"), Some(0));
        assert_eq!(voice_color_subbank("cl12"), Some(11));
        assert_eq!(voice_color_subbank("clr"), None);
        assert_eq!(voice_color_subbank("ene"), None);
    }

    #[test]
    fn resampling_keeps_both_ends() {
        assert_eq!(resample_curve(&[0.0, 10.0], 3), Some(vec![0.0, 5.0, 10.0]));
        assert_eq!(resample_curve(&[4.0, 10.0], 1), Some(vec![4.0]));
        assert_eq!(resample_curve(&[], 3), None);
    }

    #[test]
    fn padded_resampling_maps_head_body_and_tail_separately() {
        let curve = [1.0, 1.0, 2.0, 4.0, 6.0, 9.0, 9.0];

        let resampled = resample_padded_curve(&curve, 6, 2, 2, 1, 1, 10.0, 20.0).unwrap();

        assert_eq!(resampled, vec![1.0, 2.0, 6.0, 6.0, 6.0, 9.0]);
    }
}
