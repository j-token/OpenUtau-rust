//! `EnunuPhonemizer`, `EnunuEnglishPhonemizer` and `EnunuKoreanPhonemizer`: the ENUNU server times
//! the phonemes of the whole part, written to it as a UST.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use openutau_core::util::path_manager::PathManager;
use openutau_phonemizers::base::{chinese, korean};
use openutau_phonemizers::g2p::{arpabet_g2p, G2pDictionary, G2pFallbacks, G2pRef};

use crate::client::EnunuClient;
use crate::connection::{EnunuConnection, TimingResponse};
use crate::korean_setting;
use crate::singer::EnunuSinger;
use crate::utils::{read_lines, split_whitespace_keep_empty, write_ust, EnunuNote, HashWriter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnunuLanguage {
    /// `EnunuPhonemizer`: lyrics as written, single hanzi as pinyin.
    Japanese,
    /// `EnunuEnglishPhonemizer`: words split into notes of ARPAbet phonemes.
    English,
    /// `EnunuKoreanPhonemizer`.
    Korean,
}

/// A timed label phoneme; `position` is in 0.1 ms.
#[derive(Clone, Debug, PartialEq)]
struct LabelPhoneme {
    phoneme: String,
    position: i32,
}

pub struct EnunuPhonemizer {
    language: EnunuLanguage,
    singer: Option<SingerRef>,
    /// English: rebuilt in `set_up` after a singer change, since the plugin folder comes with the context.
    g2p: Option<G2pRef>,
    part_result: HashMap<i32, Vec<LabelPhoneme>>,
}

fn enunu_singer(singer: &Option<SingerRef>) -> Option<&EnunuSinger> {
    singer.as_ref()?.as_any().downcast_ref::<EnunuSinger>()
}

fn group_duration(group: &[Note]) -> i32 {
    group.iter().map(|n| n.duration).sum()
}

/// Lines of three fields, start and end in 100 ns, then the phoneme.
fn parse_label(path: &Path) -> anyhow::Result<Vec<LabelPhoneme>> {
    let bytes = std::fs::read(path)?;
    let text = encoding_rs::UTF_8.decode(&bytes).0;
    Ok(read_lines(&text)
        .into_iter()
        .filter_map(|line| {
            let parts = split_whitespace_keep_empty(line);
            if parts.len() != 3 {
                return None;
            }
            let position: i64 = parts[0].trim().parse().ok()?;
            parts[1].trim().parse::<i64>().ok()?;
            Some(LabelPhoneme { phoneme: parts[2].to_string(), position: (position / 1000) as i32 })
        })
        .collect())
}

/// The note index of every score label: a new UST note starts where the label position changes.
fn label_to_note_index(score_path: &Path, enunu_notes: &[EnunuNote]) -> anyhow::Result<Vec<i32>> {
    let mut result = Vec::new();
    let mut last_position = 0;
    let mut index = 0;
    for phoneme in parse_label(score_path)? {
        if phoneme.position != last_position {
            index += 1;
            last_position = phoneme.position;
        }
        let note = enunu_notes.get(index).ok_or_else(|| anyhow::anyhow!("Index was outside the bounds of the array."))?;
        result.push(note.note_index);
    }
    Ok(result)
}

fn rest(length: i32) -> EnunuNote {
    EnunuNote { lyric: "R".into(), length, note_num: 60, note_index: -1, ..Default::default() }
}

/// Rests fill the gaps between groups; `word_notes` turns each group into its notes.
fn groups_to_enunu(groups: &[Vec<Note>], mut word_notes: impl FnMut(&[Note], usize) -> anyhow::Result<Vec<EnunuNote>>) -> anyhow::Result<Vec<EnunuNote>> {
    let mut result = Vec::new();
    let mut position = 0;
    let mut index = 0;
    while index < groups.len() {
        if position < groups[index][0].position {
            result.push(rest(groups[index][0].position - position));
            position = groups[index][0].position;
        } else {
            let notes = word_notes(&groups[index], index)?;
            position += notes.iter().map(|n| n.length).sum::<i32>();
            result.extend(notes);
            index += 1;
        }
    }
    Ok(result)
}

fn simple_result(lyric: &str, length: i32, note_num: i32) -> Vec<EnunuNote> {
    vec![EnunuNote { lyric: lyric.into(), length, note_num, note_index: -1, ..Default::default() }]
}

/// Does this note extend the previous syllable?
fn is_syllable_vowel_extension_note(note: &Note) -> bool {
    note.lyric.starts_with("+~") || note.lyric.starts_with("+*")
}

/// `EnunuEnglishPhonemizer.ProcessWord`: one UST note per syllable, aligned to the extension notes.
fn process_word(g2p: &dyn openutau_phonemizers::g2p::G2p, notes: &[Note], note_index: usize) -> anyhow::Result<Vec<EnunuNote>> {
    let note = &notes[0];
    let total_length = group_duration(notes);
    if let Some(lyric) = note.lyric.strip_prefix('?') {
        return Ok(simple_result(lyric, total_length, note.tone));
    }
    let symbols = match note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
        Some(hint) => Some(split_whitespace_keep_empty(hint).into_iter().filter(|s| g2p.is_valid_symbol(s)).map(String::from).collect()),
        None => g2p.query(&note.lyric.to_lowercase()),
    };
    let Some(symbols) = symbols.filter(|s: &Vec<String>| !s.is_empty()) else {
        return Ok(simple_result(&note.lyric, total_length, note.tone));
    };
    let is_vowel: Vec<bool> = symbols.iter().map(|s| g2p.is_vowel(s)).collect();

    // (symbol index, position, manually aligned): every note takes one syllable; "+n" aligns
    // to the n-th phoneme.
    let mut alignments: Vec<(i32, i32, bool)> = Vec::new();
    let non_extension_notes: Vec<&Note> = notes.iter().filter(|n| !is_syllable_vowel_extension_note(n)).collect();
    for (i, &vowel) in is_vowel.iter().enumerate() {
        if vowel && alignments.len() < non_extension_notes.len() {
            alignments.push((i as i32, non_extension_notes[alignments.len()].position - notes[0].position, false));
        }
    }
    let mut position = notes[0].duration;
    for extension in &notes[1..] {
        let mut chars = extension.lyric.chars();
        if chars.next().is_none() {
            anyhow::bail!("startIndex cannot be larger than length of string.");
        }
        if let Ok(index) = chars.as_str().trim().parse::<i32>() {
            alignments.push((index - 1, position, true));
        }
        position += extension.duration;
    }
    alignments.push((symbols.len() as i32, position, true));
    alignments.sort_by_key(|a| a.0);
    let mut i = 0;
    while i < alignments.len() {
        if alignments[i].2 {
            while i > 0 && (alignments[i - 1].1 >= alignments[i].1 || alignments[i - 1].0 == alignments[i].0) {
                alignments.remove(i - 1);
                i -= 1;
            }
            while i + 1 < alignments.len() && (alignments[i + 1].1 <= alignments[i].1 || alignments[i + 1].0 == alignments[i].0) {
                alignments.remove(i + 1);
            }
        }
        i += 1;
    }
    alignments.remove(0);

    let mut enunu_notes = Vec::new();
    let mut start_index = 0usize;
    let mut start_tick = 0;
    for (symbol_index, tick, _) in alignments {
        let end_index = symbol_index.max(0) as usize;
        let lyric: String = symbols.get(start_index..end_index).unwrap_or(&[]).iter().map(|s| format!("{s} ")).collect();
        enunu_notes.push(EnunuNote { lyric, length: tick - start_tick, note_num: note.tone, note_index: note_index as i32, ..Default::default() });
        start_index = end_index;
        start_tick = tick;
    }
    Ok(enunu_notes)
}

fn load_dictionary(path: &Path) -> anyhow::Result<G2pRef> {
    let text = encoding_rs::UTF_8.decode(&std::fs::read(path)?).0.into_owned();
    let mut builder = G2pDictionary::builder();
    builder.load(&text)?;
    Ok(Arc::new(builder.build()))
}

/// arpasing.yaml of the plugin folder, then of the singer, then ARPAbet.
fn load_english_g2p(singer: Option<&EnunuSinger>, plugin_dir: &Path) -> G2pRef {
    let mut g2ps = Vec::new();
    let mut files = vec![plugin_dir.join("arpasing.yaml")];
    if let Some(singer) = singer.filter(|s| openutau_core::ustx::Singer::loaded(*s)) {
        files.push(singer.location_path().join("arpasing.yaml"));
    }
    for file in files.iter().filter(|f| f.exists()) {
        match load_dictionary(file) {
            Ok(g2p) => g2ps.push(g2p),
            Err(e) => log::error!("Failed to load {}: {e:#}", file.display()),
        }
    }
    g2ps.push(arpabet_g2p());
    Arc::new(G2pFallbacks::new(g2ps))
}

impl EnunuPhonemizer {
    pub fn new(language: EnunuLanguage) -> Self {
        EnunuPhonemizer { language, singer: None, g2p: None, part_result: HashMap::new() }
    }

    fn type_name(&self) -> &'static str {
        match self.language {
            // The English phonemizer declares its own "ENUNU EN", but the base class hashes with its own field.
            EnunuLanguage::Japanese | EnunuLanguage::English => "ENUNU",
            EnunuLanguage::Korean => "ENUNU KO",
        }
    }

    fn hash_note_groups(&self, singer: &EnunuSinger, groups: &[Vec<Note>], bpm: f64) -> u64 {
        let mut writer = HashWriter::default();
        writer.string(self.type_name());
        writer.string(&singer.location_path().to_string_lossy());
        writer.f64(bpm);
        for note in groups.iter().flatten() {
            writer.string(&note.lyric);
            if self.language != EnunuLanguage::Korean {
                // Lyrics outside the table are sent as rests.
                writer.bool(singer.is_known_lyric(&note.lyric));
            }
            if let Some(hint) = &note.phonetic_hint {
                writer.string(&format!("[{hint}]"));
            }
            writer.i32(note.position);
            writer.i32(note.duration);
            writer.i32(note.tone);
        }
        writer.digest()
    }

    fn note_groups_to_enunu(&self, singer: &EnunuSinger, groups: &[Vec<Note>]) -> anyhow::Result<Vec<EnunuNote>> {
        match self.language {
            EnunuLanguage::Japanese => {
                let lyrics = chinese::romanize(&groups.iter().map(|g| g[0].lyric.clone()).collect::<Vec<_>>());
                groups_to_enunu(groups, |group, index| {
                    let mut lyric = lyrics[index].clone();
                    // Lyrics outside the table would reach the model as unknown phonemes; sing them as rests.
                    if !singer.is_known_lyric(&lyric) {
                        lyric = "R".into();
                    }
                    Ok(vec![EnunuNote { lyric, length: group_duration(group), note_num: group[0].tone, note_index: index as i32, ..Default::default() }])
                })
            }
            EnunuLanguage::English => {
                let g2p = self.g2p.clone().ok_or_else(|| anyhow::anyhow!("Object reference not set to an instance of an object."))?;
                groups_to_enunu(groups, |group, index| process_word(g2p.as_ref(), group, index))
            }
            EnunuLanguage::Korean => {
                // `RomanizeNotes(notes, true, ...)` hands the phoneme tables to `ModifyLyrics`, which
                // changes only its own copy of the lyric, so Hangul lyrics are sent trimmed.
                let mut lyrics = Vec::with_capacity(groups.len());
                for group in groups {
                    let lyric = &group[0].lyric;
                    lyrics.push(if korean::is_hangeul(Some(lyric))? { lyric.trim().to_string() } else { lyric.clone() });
                }
                groups_to_enunu(groups, |group, index| {
                    Ok(vec![EnunuNote {
                        lyric: lyrics[index].clone(),
                        length: group_duration(group),
                        note_num: group[0].tone,
                        note_index: index as i32,
                        ..Default::default()
                    }])
                })
            }
        }
    }

    fn request_timing(&self, singer: &EnunuSinger, ust_path: &Path) -> anyhow::Result<()> {
        let ust = ust_path.to_string_lossy();
        if self.language == EnunuLanguage::Korean {
            let response: TimingResponse = EnunuClient::inst().send_request(&["timing", &ust])?;
            if let Some(error) = response.error {
                anyhow::bail!("{error}");
            }
            return Ok(());
        }
        let voicebank_name_hash = format!("{:016x}", singer.voicebank_name_hash());
        log::info!("{}:{voicebank_name_hash}", openutau_core::ustx::Singer::name(singer));
        EnunuConnection::inst().timing(&ust, &voicebank_name_hash)?;
        Ok(())
    }
}

impl Phonemizer for EnunuPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        if self.language == EnunuLanguage::Korean {
            let Some(singer) = singer.filter(|s| s.singer_type() == openutau_core::ustx::USingerType::Enunu) else {
                return Ok(());
            };
            self.singer = Some(singer.clone()).filter(|s| s.as_any().is::<EnunuSinger>());
            korean_setting::initialize(Path::new(&singer.location()))?;
            return Ok(());
        }
        self.singer = singer.filter(|s| s.as_any().is::<EnunuSinger>());
        self.g2p = None;
        Ok(())
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.part_result.clear();
        if self.language == EnunuLanguage::English && self.g2p.is_none() {
            self.g2p = Some(load_english_g2p(enunu_singer(&self.singer), &ctx.plugin_dir));
        }
        let Some(singer) = enunu_singer(&self.singer) else {
            return Ok(());
        };
        if groups.is_empty() {
            return Ok(());
        }
        let bpm = ctx.time_axis.get_bpm_at_tick(groups[0][0].position);
        let hash = self.hash_note_groups(singer, groups, bpm);
        let tmp_path = PathManager::inst().cache_path.join(format!("lab-{hash:016x}"));
        let ust_path = PathBuf::from(format!("{}.tmp", tmp_path.display()));
        let enutmp_path = PathBuf::from(format!("{}_enutemp", tmp_path.display()));
        let score_path = enutmp_path.join("score.lab");
        let timing_path = enutmp_path.join("timing.lab");
        let enunu_notes = self.note_groups_to_enunu(singer, groups)?;
        if !score_path.exists() || !timing_path.exists() {
            write_ust(&enunu_notes, bpm, &singer.location_path().to_string_lossy(), &ust_path)?;
            self.request_timing(singer, &ust_path)?;
        }
        let note_indexes = label_to_note_index(&score_path, &enunu_notes)?;
        let timing = parse_label(&timing_path)?;
        let mut by_note: IndexMap<i32, Vec<LabelPhoneme>> = IndexMap::new();
        for (phoneme, note_index) in timing.into_iter().zip(note_indexes) {
            by_note.entry(note_index).or_default().push(phoneme);
        }
        for (note_index, phonemes) in by_note {
            if note_index >= 0 {
                let group = groups.get(note_index as usize).ok_or_else(|| anyhow::anyhow!("Index was outside the bounds of the array."))?;
                self.part_result.insert(group[0].position, phonemes);
            }
        }
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        _prev_neighbour: Option<&Note>,
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let Some(phonemes) = self.part_result.get(&notes[0].position) else {
            anyhow::bail!("Part result not found");
        };
        Ok(PhonemizerResult {
            phonemes: phonemes
                .iter()
                .map(|p| Phoneme::new(p.phoneme.clone(), ctx.ms_to_tick(p.position as f64 * 0.1) - notes[0].position))
                .collect(),
        })
    }

    fn clean_up(&mut self) {
        self.part_result.clear();
    }
}

#[cfg(test)]
mod tests {
    use openutau_phonemizers::g2p::G2p;

    use super::*;

    fn note(lyric: &str, position: i32, duration: i32) -> Note {
        Note { lyric: lyric.into(), tone: 60, position, duration, ..Default::default() }
    }

    fn english_g2p() -> G2pDictionary {
        let mut builder = G2pDictionary::builder();
        builder.add_symbol("h", false).add_symbol("ah", true).add_symbol("l", false).add_symbol("ow", true);
        builder.add_entry("hello", ["h", "ah", "l", "ow"]);
        builder.build()
    }

    fn lyrics_and_lengths(notes: &[EnunuNote]) -> Vec<(&str, i32, i32)> {
        notes.iter().map(|n| (n.lyric.as_str(), n.length, n.note_index)).collect()
    }

    #[test]
    fn labels_need_exactly_three_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timing.lab");
        std::fs::write(&path, "0 2500000 pau\n2500000 3000000 k\nbad line\n3000000 x a\n").unwrap();

        let phonemes = parse_label(&path).unwrap();

        assert_eq!(phonemes, vec![LabelPhoneme { phoneme: "pau".into(), position: 0 }, LabelPhoneme { phoneme: "k".into(), position: 2500 }]);
    }

    #[test]
    fn score_labels_map_to_the_notes_by_position_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.lab");
        std::fs::write(&path, "0 10 pau\n10 20 k\n10 20 a\n20 30 s\n").unwrap();
        let notes = [rest(1), EnunuNote { note_index: 0, ..rest(1) }, EnunuNote { note_index: 1, ..rest(1) }];

        assert_eq!(label_to_note_index(&path, &notes).unwrap(), vec![-1, -1, -1, -1]);
        std::fs::write(&path, "0 10000 pau\n10000 20000 k\n10000 20000 a\n20000 30000 s\n").unwrap();
        assert_eq!(label_to_note_index(&path, &notes).unwrap(), vec![-1, 0, 0, 1]);
    }

    #[test]
    fn rests_fill_gaps_between_groups() {
        let groups = vec![vec![note("a", 480, 240)], vec![note("b", 720, 240), note("+", 960, 240)]];

        let notes = groups_to_enunu(&groups, |group, index| Ok(vec![EnunuNote { lyric: group[0].lyric.clone(), length: group_duration(group), note_index: index as i32, ..Default::default() }]))
            .unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("R", 480, -1), ("a", 240, 0), ("b", 480, 1)]);
    }

    #[test]
    fn english_word_is_split_into_one_note_per_syllable() {
        let g2p = english_g2p();
        let word = [note("hello", 0, 480), note("+", 480, 240)];

        let notes = process_word(&g2p, &word, 3).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("h ah l ", 480, 3), ("ow ", 240, 3)]);
    }

    #[test]
    fn english_word_without_extension_notes_stays_one_note() {
        let notes = process_word(&english_g2p(), &[note("hello", 0, 480)], 0).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("h ah l ow ", 480, 0)]);
    }

    #[test]
    fn english_plus_number_aligns_to_that_phoneme() {
        let notes = process_word(&english_g2p(), &[note("hello", 0, 480), note("+3", 480, 240)], 0).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("h ah ", 480, 0), ("l ow ", 240, 0)]);
    }

    #[test]
    fn english_question_mark_sends_the_rest_of_the_lyric_as_is() {
        let notes = process_word(&english_g2p(), &[note("?a i", 0, 480), note("+", 480, 240)], 0).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("a i", 720, -1)]);
    }

    #[test]
    fn english_unknown_word_is_sent_as_written() {
        let g2p = english_g2p();
        assert!(!g2p.is_vowel("x"));

        let notes = process_word(&g2p, &[note("xyz", 0, 480)], 0).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("xyz", 480, -1)]);
    }

    #[test]
    fn korean_lyrics_are_sent_unchanged() {
        let phonemizer = EnunuPhonemizer::new(EnunuLanguage::Korean);
        let singer = EnunuSinger::new(openutau_classic::Voicebank::default());

        let notes = phonemizer.note_groups_to_enunu(&singer, &[vec![note("안녕 ", 0, 480)], vec![note("a", 480, 480)]]).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("안녕", 480, 0), ("a", 480, 1)]);
    }

    #[test]
    fn japanese_lyrics_outside_the_table_become_rests() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("enuconfig.yaml"), "table_path: kana.table\n").unwrap();
        std::fs::write(dir.path().join("kana.table"), "あ a\n").unwrap();
        let singer = EnunuSinger::new(openutau_classic::Voicebank { file: dir.path().join("character.txt"), ..Default::default() });
        singer.load().unwrap();
        let phonemizer = EnunuPhonemizer::new(EnunuLanguage::Japanese);

        let notes = phonemizer.note_groups_to_enunu(&singer, &[vec![note("あ", 0, 480)], vec![note("ぬ", 480, 480)]]).unwrap();

        assert_eq!(lyrics_and_lengths(&notes), vec![("あ", 480, 0), ("R", 480, 1)]);
    }

    #[test]
    fn process_converts_label_time_to_ticks_relative_to_the_note() {
        let mut phonemizer = EnunuPhonemizer::new(EnunuLanguage::Japanese);
        phonemizer.part_result.insert(480, vec![LabelPhoneme { phoneme: "k".into(), position: 4500 }, LabelPhoneme { phoneme: "a".into(), position: 5000 }]);
        let ctx = PhonemizerContext::default();

        let result = phonemizer.process(&[note("か", 480, 480)], None, None, None, None, &[], &ctx).unwrap();

        let phonemes: Vec<(&str, i32)> = result.phonemes.iter().map(|p| (p.phoneme.as_str(), p.position)).collect();
        assert_eq!(phonemes, vec![("k", -48), ("a", 0)]);
    }

    #[test]
    fn process_without_a_result_fails() {
        let mut phonemizer = EnunuPhonemizer::new(EnunuLanguage::Japanese);

        let error = phonemizer.process(&[note("a", 0, 480)], None, None, None, None, &[], &PhonemizerContext::default()).unwrap_err();

        assert_eq!(error.to_string(), "Part result not found");
    }
}
