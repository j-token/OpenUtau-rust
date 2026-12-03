//! `EnunuOnnxPhonemizer` and `EnunuOnnxEnglishPhonemizer` (ENUNU X): the ENUNU timing pipeline in
//! process. Notes become HTS labels, a question set turns them into linguistic features, and the
//! voicebank's NNSVS duration model (exported to ONNX) times the phonemes. No Python needed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, ensure, Context};
use indexmap::IndexMap;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use openutau_core::util::{music_math, TimeAxis};
use openutau_ml::onnx::{self, OnnxRunnerChoice};
use openutau_phonemizers::g2p::{arpabet_g2p, G2pDictionary, G2pDictionaryData, G2pFallbacks, G2pRef};

use super::config::{EnunuOnnxConfig, EnunuOnnxModelConfig, RedirectionDict};
use super::hts::{dump, HtsNote, HtsPhoneme};
use super::label::{load_labels, load_question_set, BinaryQuestions, NumericQuestions};
use super::merlin::linguistic_features;
use super::scaler::Scaler;
use crate::utils::{read_lines, read_text, split_whitespace_keep_empty};

const VOWELS: [&str; 13] = ["a", "i", "u", "e", "o", "A", "I", "U", "E", "O", "N", "ae", "AE"];
const BREAKS: [&str; 2] = ["br", "cl"];
const PAUSES: [&str; 1] = ["pau"];
const SILENCES: [&str; 1] = ["sil"];
const DEFAULT_PAUSE: &str = "pau";
/// Time reserved before a sentence for its leading consonants.
const PADDING_MS: i32 = 500;

const NULL_REFERENCE: &str = "Object reference not set to an instance of an object.";

/// The phoneme type of the HTS labels: v vowel, p pause, s silence, b break, c consonant.
pub fn phoneme_type(phoneme: &str) -> &'static str {
    if phoneme == "xx" {
        "xx"
    } else if VOWELS.contains(&phoneme) {
        "v"
    } else if PAUSES.contains(&phoneme) {
        "p"
    } else if SILENCES.contains(&phoneme) {
        "s"
    } else if BREAKS.contains(&phoneme) {
        "b"
    } else {
        "c"
    }
}

/// Positions (ms) of phonemes with these durations (ms) scaled by `ratio`, ending at `end_ms`.
pub fn stretch(durations: &[f64], ratio: f64, end_ms: f64) -> Vec<f64> {
    let total: f64 = durations.iter().sum();
    let mut position = end_ms - total * ratio;
    durations
        .iter()
        .map(|duration| {
            let start = position;
            position += duration * ratio;
            start
        })
        .collect()
}

fn is_syllable_vowel_extension_note(note: &Note) -> bool {
    note.lyric.starts_with("+~") || note.lyric.starts_with("+*")
}

/// The pronunciation table: `lyric phonemes...` lines (.table) or `KEY="a,b"` lines (.conf).
fn load_dict(path: &Path, encoding: &'static encoding_rs::Encoding) -> anyhow::Result<IndexMap<String, Vec<String>>> {
    let text = read_text(path, encoding)?;
    let mut dict = IndexMap::new();
    if path.to_string_lossy().ends_with(".conf") {
        dict.insert("SILENCES".to_string(), vec!["sil".to_string()]);
        dict.insert("PAUSES".to_string(), vec!["pau".to_string()]);
        dict.insert("BREAK".to_string(), vec!["br".to_string()]);
        for line in read_lines(&text).into_iter().filter(|l| l.contains('=')) {
            let parts: Vec<&str> = line.split('=').collect();
            dict.insert(parts[0].to_string(), parts[1].trim_matches('"').split(',').map(String::from).collect());
        }
    } else {
        for line in read_lines(&text) {
            let parts = split_whitespace_keep_empty(line);
            dict.insert(parts[0].to_string(), parts[1..].iter().map(|s| s.to_string()).collect());
        }
    }
    Ok(dict)
}

fn load_dictionary_file(path: &Path) -> anyhow::Result<G2pRef> {
    let mut builder = G2pDictionary::builder();
    builder.load(&read_text(path, encoding_rs::UTF_8)?)?;
    Ok(Arc::new(builder.build()))
}

pub struct EnunuOnnxPhonemizer {
    english: bool,
    phone_dict: IndexMap<String, Vec<String>>,
    binary: BinaryQuestions,
    numeric: NumericQuestions,
    pitch_indices: Vec<usize>,
    duration_model: Option<ort::session::Session>,
    duration_in_scaler: Scaler,
    duration_out_scaler: Scaler,
    g2p: Option<G2pRef>,
    redirection: Option<RedirectionDict>,
    /// Never cleared, as in C#.
    part_result: HashMap<i32, Vec<(String, i32)>>,
}

impl EnunuOnnxPhonemizer {
    pub fn new(english: bool) -> Self {
        EnunuOnnxPhonemizer {
            english,
            phone_dict: IndexMap::new(),
            binary: Vec::new(),
            numeric: Vec::new(),
            pitch_indices: Vec::new(),
            duration_model: None,
            duration_in_scaler: Scaler::default(),
            duration_out_scaler: Scaler::default(),
            g2p: None,
            redirection: None,
            part_result: HashMap::new(),
        }
    }

    /// enunux.yaml symbols, then the table, then the enunux.yaml entries, then the table again.
    fn load_g2p(&self, root_path: &Path, encoding: &'static encoding_rs::Encoding) -> G2pRef {
        let enunux_path = root_path.join("enunux.yaml");
        if self.english {
            let mut g2ps = Vec::new();
            if enunux_path.exists() {
                match load_dictionary_file(&enunux_path) {
                    Ok(g2p) => g2ps.push(g2p),
                    Err(e) => log::error!("Failed to load {}: {e:#}", enunux_path.display()),
                }
            }
            g2ps.push(arpabet_g2p());
            return Arc::new(G2pFallbacks::new(g2ps));
        }
        let mut builder = G2pDictionary::builder();
        if enunux_path.exists() {
            match read_text(&enunux_path, encoding).and_then(|text| G2pDictionaryData::parse(&text)) {
                Ok(data) => {
                    for symbol in &data.symbols {
                        builder.add_symbol_type(&symbol.symbol, &symbol.r#type);
                    }
                    for (grapheme, phonemes) in &self.phone_dict {
                        builder.add_entry(grapheme, phonemes);
                    }
                    for entry in &data.entries {
                        builder.add_entry(&entry.grapheme, &entry.phonemes);
                    }
                }
                Err(e) => log::error!("Failed to load Dictionary: {e:#}"),
            }
        }
        for (grapheme, phonemes) in &self.phone_dict {
            builder.add_entry(grapheme, phonemes);
        }
        Arc::new(G2pFallbacks::new(vec![Arc::new(builder.build())]))
    }

    /// Each step that fails is logged and ends the loading, keeping what earlier singers left.
    fn load_singer(&mut self, singer: &SingerRef) {
        let location = PathBuf::from(singer.location());
        let root_path = if location.join("enunux").join("enuconfig.yaml").exists() { location.join("enunux") } else { location };
        let encoding = singer.text_file_encoding().encoding();
        let config_path = root_path.join("enuconfig.yaml");
        let config = match EnunuOnnxModelConfig::load(&config_path, encoding_rs::UTF_8) {
            Ok(config) => config,
            Err(e) => return log::error!("failed to load enuconfig from {}: {e:#}", config_path.display()),
        };

        let question_path = root_path.join(config.question_path.as_deref().unwrap_or(""));
        let questions = read_text(&question_path, encoding).and_then(|text| load_question_set(&read_lines(&text), true, true));
        match questions {
            Ok((binary, numeric)) => {
                self.pitch_indices = (binary.len()..binary.len() + 3).collect();
                self.binary = binary;
                self.numeric = numeric;
            }
            Err(e) => return log::error!("failed to load question set from {}: {e:#}", question_path.display()),
        }

        let checkpoint = config.duration.as_ref().and_then(|d| d.checkpoint.clone()).unwrap_or_default();
        let mut model_path = root_path.join(config.model_dir.as_deref().unwrap_or("")).join("duration").join(checkpoint).to_string_lossy().into_owned();
        if let Some(stem) = model_path.strip_suffix(".pth") {
            model_path = format!("{stem}.onnx");
        }
        match onnx::session_from_file(Path::new(&model_path), OnnxRunnerChoice::Cpu) {
            Ok(session) => self.duration_model = Some(session),
            Err(e) => return log::error!("failed to load duration model from {model_path}: {e:#}"),
        }

        let stats_dir = root_path.join(config.stats_dir.as_deref().unwrap_or(""));
        match Scaler::load(&stats_dir.join("in_duration_scaler.json"), encoding) {
            Ok(scaler) => self.duration_in_scaler = scaler,
            Err(e) => return log::error!("failed to load Scaler: {e:#}"),
        }
        match Scaler::load(&stats_dir.join("out_duration_scaler.json"), encoding) {
            Ok(scaler) => self.duration_out_scaler = scaler,
            Err(e) => return log::error!("failed to load Scaler: {e:#}"),
        }

        let enunux_path = root_path.join("enunux.yaml");
        let redirection = EnunuOnnxConfig::load(&enunux_path, encoding).and_then(|c| RedirectionDict::new(&c.redirections.unwrap_or_default()));
        match redirection {
            Ok(redirection) => self.redirection = Some(redirection),
            Err(e) => return log::error!("failed to load {}: {e:#}", enunux_path.display()),
        }

        let dict_path = root_path.join(config.table_path.as_deref().unwrap_or(""));
        match load_dict(&dict_path, encoding) {
            Ok(dict) => self.phone_dict = dict,
            Err(e) => return log::error!("failed to load ENUNU dictionary from {}: {e:#}", dict_path.display()),
        }

        // The g2p dictionary is built from the ENUNU dictionary, so it is loaded after it.
        self.g2p = Some(self.load_g2p(&root_path, encoding));
    }

    fn g2p(&self) -> anyhow::Result<&G2pRef> {
        self.g2p.as_ref().ok_or_else(|| anyhow!(NULL_REFERENCE))
    }

    /// The phonetic hint, else the g2p dictionary, else the lyric read as phonemes, else a pause.
    fn symbols(&self, note: &Note) -> anyhow::Result<Vec<String>> {
        let g2p = self.g2p()?;
        let valid = |text: &str| -> Vec<String> { split_whitespace_keep_empty(text).into_iter().filter(|s| g2p.is_valid_symbol(s)).map(String::from).collect() };
        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            return Ok(valid(hint));
        }
        if let Some(symbols) = g2p.query(&note.lyric.to_lowercase()) {
            return Ok(symbols);
        }
        let symbols = valid(&note.lyric);
        Ok(if symbols.is_empty() { vec![DEFAULT_PAUSE.to_string()] } else { symbols })
    }

    fn vowel_ids(&self, symbols: &[String]) -> anyhow::Result<Vec<usize>> {
        let g2p = self.g2p()?;
        Ok((0..symbols.len()).filter(|&i| g2p.is_vowel(&symbols[i])).collect())
    }

    /// Repeats the current vowel for every `+~` / `+*` note.
    fn apply_extensions(&self, symbols: &[String], notes: &[Note]) -> anyhow::Result<Vec<String>> {
        let mut vowel_ids = self.vowel_ids(symbols)?;
        if vowel_ids.is_empty() {
            // No syllables or all consonants: the last phoneme is taken as the vowel.
            vowel_ids.push(symbols.len() - 1);
        }
        let mut last_vowel = 0;
        let mut result: Vec<String> = symbols[..=vowel_ids[0]].to_vec();
        let mut i = 1;
        while i < notes.len() && last_vowel + 1 < vowel_ids.len() {
            if !is_syllable_vowel_extension_note(&notes[i]) {
                let prev_vowel = vowel_ids[last_vowel];
                last_vowel += 1;
                result.extend_from_slice(&symbols[prev_vowel + 1..=vowel_ids[last_vowel]]);
            } else {
                result.push(symbols[vowel_ids[last_vowel]].clone());
            }
            i += 1;
        }
        result.extend_from_slice(&symbols[vowel_ids[last_vowel] + 1..]);
        Ok(result)
    }

    /// The symbols of a note group and its notes, one per syllable: the last note is split, or
    /// extra notes are merged into the last syllable.
    fn symbols_and_vowels(&self, notes: &[Note]) -> anyhow::Result<(Vec<String>, Vec<usize>, Vec<Note>)> {
        let mut symbols = self.symbols(&notes[0])?;
        if symbols.is_empty() {
            symbols = vec![String::new()];
        }
        let symbols = self.apply_extensions(&symbols, notes)?;
        let mut vowel_ids = self.vowel_ids(&symbols)?;
        if vowel_ids.is_empty() {
            vowel_ids.push(symbols.len() - 1);
        }
        let syllable_count = vowel_ids.len();
        let notes = if notes.len() < syllable_count {
            let last = &notes[notes.len() - 1];
            let to_split = syllable_count - (notes.len() - 1);
            let duration = last.duration / to_split as i32 / 15 * 15;
            let mut split: Vec<Note> = notes[..notes.len() - 1].to_vec();
            let mut position = last.position;
            for i in 0..to_split {
                let final_duration = if i != to_split - 1 { duration } else { last.duration - duration * (to_split as i32 - 1) };
                split.push(Note { lyric: String::new(), position, duration: final_duration, tone: last.tone, phoneme_attributes: last.phoneme_attributes.clone(), ..Default::default() });
                position += final_duration;
            }
            split
        } else if notes.len() > syllable_count {
            let last = &notes[syllable_count - 1];
            let mut merged: Vec<Note> = notes[..syllable_count - 1].to_vec();
            merged.push(Note {
                lyric: String::new(),
                position: last.position,
                duration: notes[syllable_count - 1..].iter().map(|n| n.duration).sum(),
                tone: last.tone,
                phoneme_attributes: last.phoneme_attributes.clone(),
                ..Default::default()
            });
            merged
        } else {
            notes.to_vec()
        };
        Ok((symbols, vowel_ids, notes))
    }

    fn make_syllables(&self, input_notes: &[Note], start_tick: i32, time_axis: &TimeAxis) -> anyhow::Result<Vec<HtsNote>> {
        let (symbols, vowel_ids, notes) = self.symbols_and_vowels(input_notes)?;
        let first_vowel = vowel_ids[0];
        let mut syllables: Vec<(Vec<String>, &Note)> = vec![(symbols[..=first_vowel].to_vec(), &notes[0])];
        let mut consonants = Vec::new();
        for (i, symbol) in symbols.iter().enumerate().skip(first_vowel + 1) {
            if vowel_ids.contains(&i) {
                consonants.push(symbol.clone());
                syllables.push((std::mem::take(&mut consonants), &notes[syllables.len()]));
            } else {
                consonants.push(symbol.clone());
            }
        }
        syllables.last_mut().expect("the first syllable always exists").0.extend(consonants);
        Ok(syllables.into_iter().map(|(symbols, note)| make_hts_note(symbols, std::slice::from_ref(note), start_tick, time_axis)).collect())
    }

    /// One HTS phoneme per symbol, with positions in the note and distances to its vowels.
    fn note_phonemes(note: &HtsNote, note_index: usize) -> Vec<HtsPhoneme> {
        let mut phonemes: Vec<HtsPhoneme> = note.symbols.iter().map(|s| HtsPhoneme::new(s, note_index)).collect();
        let count = phonemes.len() as i32;
        let mut prev_vowel: i32 = -1;
        for (i, phoneme) in phonemes.iter_mut().enumerate() {
            let i = i as i32;
            phoneme.position = i + 1;
            phoneme.position_backward = count - i;
            phoneme.kind = phoneme_type(&phoneme.symbol).to_string();
            if phoneme.kind == "v" {
                prev_vowel = i;
            } else if prev_vowel > 0 {
                phoneme.distance_from_previous_vowel = i - prev_vowel;
            }
        }
        let mut next_vowel: i32 = -1;
        for i in (1..phonemes.len()).rev() {
            if phonemes[i].kind == "v" {
                next_vowel = i as i32;
            } else if next_vowel > 0 {
                phonemes[i].distance_to_next_vowel = next_vowel - i as i32;
            }
        }
        phonemes
    }

    fn process_part(&mut self, phrase: &[Vec<Note>], time_axis: &TimeAxis) -> anyhow::Result<()> {
        let first = &phrase[0][0];
        let last = &phrase[phrase.len() - 1][phrase[phrase.len() - 1].len() - 1];
        let offset_tick = first.position;
        let sentence_dur_ms = PADDING_MS + time_axis.ms_between_tick_pos(first.position as f64, last.end() as f64) as i32;
        let padding_ticks = time_axis.ms_pos_to_tick_pos(PADDING_MS as f64);
        let padding_note = HtsNote::new(vec!["sil".into()], 0, 0, PADDING_MS, first.position - padding_ticks, padding_ticks);

        let mut hts_phonemes = Self::note_phonemes(&padding_note, 0);
        let mut hts_notes = vec![padding_note];
        // The phoneme index of the first phoneme of each note group.
        let mut note_ph_index = vec![1usize];
        // (phoneme index, ms) where the phonemes are aligned to the notes.
        let mut align_points: Vec<(usize, f64)> = Vec::new();
        let g2p = self.g2p()?.clone();
        for group in phrase {
            for syllable in self.make_syllables(group, offset_tick, time_axis)? {
                let note_index = hts_notes.len();
                let first_vowel = syllable.symbols.iter().position(|s| g2p.is_vowel(s)).unwrap_or(0);
                align_points.push((hts_phonemes.len() + first_vowel, time_axis.tick_pos_to_ms_pos(syllable.position_ticks as f64)));
                hts_phonemes.extend(Self::note_phonemes(&syllable, note_index));
                hts_notes.push(syllable);
            }
            note_ph_index.push(hts_phonemes.len());
        }
        let last_note = &hts_notes[hts_notes.len() - 1];
        align_points.push((hts_phonemes.len(), time_axis.tick_pos_to_ms_pos((last_note.position_ticks + last_note.duration_ticks) as f64)));

        let note_count = hts_notes.len();
        for (i, note) in hts_notes.iter_mut().enumerate() {
            note.index = i as i32;
            note.index_backwards = (note_count - i) as i32;
            note.sentence_dur_ms = sentence_dur_ms;
            note.prev = i.checked_sub(1);
            note.next = (i + 1 < note_count).then_some(i + 1);
        }

        let lines: Vec<String> = (0..hts_phonemes.len()).map(|i| dump(&hts_phonemes, i, &hts_notes)).collect();
        let mut features = linguistic_features(&load_labels(&lines)?, &self.binary, &self.numeric)?;
        // log f0 conditioning. The last pitch carries over from one index to the next, as in C#.
        let mut last_midi = 60f32;
        for &index in &self.pitch_indices {
            for row in features.iter_mut() {
                let value = row.get_mut(index).ok_or_else(|| anyhow!("Index was out of range. Must be non-negative and less than the size of the collection."))?;
                if *value > 0.0 {
                    last_midi = *value;
                }
                *value = music_math::tone_to_freq(last_midi as f64).ln() as f32;
            }
        }

        let phonemes_count = features.len();
        let features_dim = features[0].len();
        let scaled: Vec<f32> = self.duration_in_scaler.transformed(&features).into_iter().flatten().collect();
        let model = self.duration_model.as_mut().ok_or_else(|| anyhow!(NULL_REFERENCE))?;
        let inputs = vec![
            ("linguistic_features", onnx::tensor(&[1, phonemes_count, features_dim], scaled)?),
            ("lengths", onnx::tensor(&[1], vec![phonemes_count as i64])?),
        ];
        let mut durations = {
            let outputs = model.run(inputs)?;
            onnx::extract::<f32>(&outputs[0])?
        };
        let out_scaler = self.duration_out_scaler.0.first().context("Index was out of range. Must be non-negative and less than the size of the collection.")?;
        out_scaler.inverse_transform(&mut durations);
        let durations: Vec<f64> = durations.into_iter().map(f64::from).collect();
        let positions = align_positions(&durations, &align_points)?;

        let redirected = self.redirection.as_ref().ok_or_else(|| anyhow!(NULL_REFERENCE))?.process(&hts_phonemes.iter().map(|p| p.symbol.clone()).collect::<Vec<_>>());
        for (group_index, group) in phrase.iter().enumerate() {
            if group[0].lyric.starts_with('+') {
                continue;
            }
            let note_ms = time_axis.tick_pos_to_ms_pos(group[0].position as f64);
            let mut note_result = Vec::new();
            for ph_index in note_ph_index[group_index]..note_ph_index[group_index + 1] {
                let name = redirected.get(ph_index).ok_or_else(|| anyhow!("Index was outside the bounds of the array."))?;
                if !name.is_empty() {
                    note_result.push((name.clone(), time_axis.ticks_between_ms_pos(note_ms, positions[ph_index - 1])));
                }
            }
            self.part_result.insert(group[0].position, note_result);
        }
        Ok(())
    }
}

/// `makeHtsNote`: times in ms from the sentence start, after the padding.
fn make_hts_note(symbols: Vec<String>, group: &[Note], start_tick: i32, time_axis: &TimeAxis) -> HtsNote {
    let first = &group[0];
    let last = &group[group.len() - 1];
    HtsNote::new(
        symbols,
        first.tone,
        time_axis.ms_between_tick_pos(start_tick as f64, first.position as f64) as i32 + PADDING_MS,
        time_axis.ms_between_tick_pos(start_tick as f64, last.end() as f64) as i32 + PADDING_MS,
        first.position,
        last.end() - first.position,
    )
}

/// Phoneme positions (ms) from the predicted durations. The leading consonants keep their length
/// before the first align point; each span between align points is scaled to fit. `positions[i]`
/// is the position of phoneme `i + 1`, offset by one as in C#.
fn align_positions(durations: &[f64], align_points: &[(usize, f64)]) -> anyhow::Result<Vec<f64>> {
    let range = |start: usize, count: usize| -> anyhow::Result<&[f64]> {
        durations.get(start..start + count).ok_or_else(|| anyhow!("Offset and length were out of bounds for the array or count is greater than the number of elements from index to the end of the source collection."))
    };
    let (first_index, first_ms) = align_points[0];
    ensure!(first_index >= 1, "Non-negative number required.");
    let mut positions = stretch(range(0, first_index - 1)?, 1.0, first_ms);
    for pair in align_points.windows(2) {
        let ((current_index, current_ms), (next_index, next_ms)) = (pair[0], pair[1]);
        let group = range(current_index, next_index - current_index)?;
        let ratio = (next_ms - current_ms) / group.iter().sum::<f64>();
        positions.extend(stretch(group, ratio, next_ms));
    }
    Ok(positions)
}

impl Phonemizer for EnunuOnnxPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        if let Some(singer) = singer {
            self.load_singer(&singer);
        }
        Ok(())
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        if groups.is_empty() {
            return Ok(());
        }
        let mut phrase_start = 0;
        for i in 1..groups.len() {
            let connected = groups[i - 1][groups[i - 1].len() - 1].end() == groups[i][0].position;
            if !connected {
                self.process_part(&groups[phrase_start..i], &ctx.time_axis)?;
                phrase_start = i;
            }
        }
        self.process_part(&groups[phrase_start..], &ctx.time_axis)
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        _prev_neighbour: Option<&Note>,
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        _ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let phonemes = self.part_result.get(&notes[0].position).ok_or_else(|| anyhow!("Part result not found"))?;
        Ok(PhonemizerResult { phonemes: phonemes.iter().map(|(name, position)| Phoneme::new(name.clone(), *position)).collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(lyric: &str, position: i32, duration: i32) -> Note {
        Note { lyric: lyric.into(), tone: 60, position, duration, ..Default::default() }
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    fn phonemizer_with_table() -> EnunuOnnxPhonemizer {
        let mut phonemizer = EnunuOnnxPhonemizer::new(false);
        phonemizer.phone_dict = IndexMap::from([("ka".to_string(), strings(&["k", "a"])), ("kai".to_string(), strings(&["k", "a", "i"]))]);
        let mut builder = G2pDictionary::builder();
        for (symbol, kind) in [("k", "stop"), ("a", "vowel"), ("i", "vowel"), ("pau", "pause")] {
            builder.add_symbol_type(symbol, kind);
        }
        for (grapheme, phonemes) in &phonemizer.phone_dict {
            builder.add_entry(grapheme, phonemes);
        }
        phonemizer.g2p = Some(Arc::new(builder.build()));
        phonemizer
    }

    #[test]
    fn phoneme_types_follow_the_fixed_lists() {
        let types: Vec<&str> = ["a", "N", "pau", "sil", "cl", "k", "xx"].iter().map(|p| phoneme_type(p)).collect();

        assert_eq!(types, vec!["v", "v", "p", "s", "b", "c", "xx"]);
    }

    #[test]
    fn stretch_scales_durations_to_end_at_the_given_time() {
        assert_eq!(stretch(&[10.0, 20.0], 2.0, 100.0), vec![40.0, 60.0]);
        assert!(stretch(&[], 1.0, 5.0).is_empty());
    }

    #[test]
    fn align_positions_are_offset_by_one_phoneme() {
        let positions = align_positions(&[500.0, 50.0, 100.0, 100.0], &[(2, 1000.0), (4, 1400.0)]).unwrap();

        assert_eq!(positions, vec![1000.0 - 500.0, 1000.0, 1200.0]);
    }

    #[test]
    fn symbols_come_from_hint_then_dictionary_then_lyric_then_pause() {
        let phonemizer = phonemizer_with_table();

        assert_eq!(phonemizer.symbols(&Note { phonetic_hint: Some("k x a".into()), ..note("zz", 0, 1) }).unwrap(), strings(&["k", "a"]));
        assert_eq!(phonemizer.symbols(&note("KA", 0, 1)).unwrap(), strings(&["k", "a"]));
        assert_eq!(phonemizer.symbols(&note("k i", 0, 1)).unwrap(), strings(&["k", "i"]));
        assert_eq!(phonemizer.symbols(&note("zz", 0, 1)).unwrap(), strings(&["pau"]));
    }

    #[test]
    fn extension_notes_repeat_the_vowel() {
        let phonemizer = phonemizer_with_table();

        let symbols = phonemizer.apply_extensions(&strings(&["k", "a", "i"]), &[note("kai", 0, 480), note("+~", 480, 240), note("+", 720, 240)]).unwrap();

        assert_eq!(symbols, strings(&["k", "a", "a", "i"]));
    }

    #[test]
    fn missing_syllable_notes_are_split_from_the_last_note() {
        let phonemizer = phonemizer_with_table();

        let (symbols, vowels, notes) = phonemizer.symbols_and_vowels(&[note("kai", 0, 480)]).unwrap();

        assert_eq!(symbols, strings(&["k", "a", "i"]));
        assert_eq!(vowels, vec![1, 2]);
        assert_eq!(notes.iter().map(|n| (n.position, n.duration)).collect::<Vec<_>>(), vec![(0, 240), (240, 240)]);
    }

    #[test]
    fn extra_notes_merge_into_the_last_syllable() {
        let phonemizer = phonemizer_with_table();

        let (_, _, notes) = phonemizer.symbols_and_vowels(&[note("ka", 0, 480), note("+", 480, 100), note("+", 580, 100)]).unwrap();

        assert_eq!(notes.iter().map(|n| (n.position, n.duration)).collect::<Vec<_>>(), vec![(0, 680)]);
    }

    #[test]
    fn syllables_carry_their_consonants_and_trailing_ones_go_last() {
        let phonemizer = phonemizer_with_table();
        let time_axis = TimeAxis::default();

        let syllables = phonemizer
            .make_syllables(&[Note { phonetic_hint: Some("k a k i k".into()), ..note("x", 480, 480) }, note("+", 960, 480)], 480, &time_axis)
            .unwrap();

        let summary: Vec<(Vec<String>, i32, i32, i32)> = syllables.iter().map(|s| (s.symbols.clone(), s.start_ms, s.end_ms, s.position_ticks)).collect();
        assert_eq!(summary, vec![(strings(&["k", "a"]), 500, 1000, 480), (strings(&["k", "i", "k"]), 1000, 1500, 960)]);
    }

    #[test]
    fn note_phonemes_count_positions_and_vowel_distances() {
        let note = HtsNote::new(strings(&["k", "a", "s", "t", "i", "n"]), 60, 0, 100, 0, 480);

        let phonemes = EnunuOnnxPhonemizer::note_phonemes(&note, 0);

        let summary: Vec<(&str, i32, i32, i32, i32)> = phonemes
            .iter()
            .map(|p| (p.kind.as_str(), p.position, p.position_backward, p.distance_from_previous_vowel, p.distance_to_next_vowel))
            .collect();
        assert_eq!(
            summary,
            vec![("c", 1, 6, -1, -1), ("v", 2, 5, -1, -1), ("c", 3, 4, 1, 2), ("c", 4, 3, 2, 1), ("v", 5, 2, -1, -1), ("c", 6, 1, 1, -1)]
        );
    }

    #[test]
    fn table_and_conf_dictionaries_load() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("kana.table");
        let conf = dir.path().join("jp.conf");
        std::fs::write(&table, "か k a\nん N\n").unwrap();
        std::fs::write(&conf, "VOWELS=\"a,i\"\nnot a setting\n").unwrap();

        let table = load_dict(&table, encoding_rs::UTF_8).unwrap();
        let conf = load_dict(&conf, encoding_rs::UTF_8).unwrap();

        assert_eq!(table["か"], strings(&["k", "a"]));
        assert_eq!(conf.keys().collect::<Vec<_>>(), vec!["SILENCES", "PAUSES", "BREAK", "VOWELS"]);
        assert_eq!(conf["VOWELS"], strings(&["a", "i"]));
    }

    #[test]
    fn process_without_a_result_fails() {
        let mut phonemizer = EnunuOnnxPhonemizer::new(false);

        let error = phonemizer.process(&[note("a", 0, 480)], None, None, None, None, &[], &PhonemizerContext::default()).unwrap_err();

        assert_eq!(error.to_string(), "Part result not found");
    }

    #[test]
    #[ignore = "needs an ENUNU X voicebank: set ENUNUX_TEST_VOICE to its folder"]
    fn installed_voicebank_times_a_phrase() {
        let dir = PathBuf::from(std::env::var("ENUNUX_TEST_VOICE").unwrap());
        let voicebank = openutau_classic::Voicebank { file: dir.join("character.txt"), ..Default::default() };
        let singer: SingerRef = crate::singer::EnunuSinger::new(voicebank);
        let mut phonemizer = EnunuOnnxPhonemizer::new(false);
        phonemizer.set_singer(Some(singer)).unwrap();
        let groups = vec![vec![note("あ", 480, 480)], vec![note("か", 960, 480)]];
        let ctx = PhonemizerContext::default();

        phonemizer.set_up(&groups, &ctx).unwrap();
        let result = phonemizer.process(&groups[1], None, None, None, None, &[], &ctx).unwrap();

        assert!(!result.phonemes.is_empty());
    }
}
