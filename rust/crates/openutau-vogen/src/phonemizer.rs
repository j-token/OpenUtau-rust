//! `VogenBasePhonemizer`, `VogenMandarinPhonemizer` and `VogenYuePhonemizer`: the bundled g2p and
//! prosody models time the phonemes of each phrase in `set_up`.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use openutau_ml::onnx::{self, OnnxRunnerChoice, SharedSession};
use ort::value::Tensor;

use crate::data;
use crate::trie::{split_lines, TrieNode};

const PADDING: f32 = 1000.0;

struct Models {
    g2p: SharedSession,
    prosody: SharedSession,
}

fn load_models(g2p: &[u8], prosody: &[u8]) -> Result<Models, String> {
    let session = |model: &[u8]| onnx::session_from_memory(model, OnnxRunnerChoice::Cpu).map(SharedSession::new).map_err(|e| format!("{e:#}"));
    Ok(Models { g2p: session(g2p)?, prosody: session(prosody)? })
}

static MANDARIN: Lazy<Result<Models, String>> = Lazy::new(|| load_models(data::G2P_MAN, data::PO_MAN));
static YUE: Lazy<Result<Models, String>> = Lazy::new(|| load_models(data::G2P_YUE, data::PO_YUE));
static YUE_TRIE: Lazy<TrieNode> = Lazy::new(|| TrieNode::load_dictionary(&split_lines(data::YUE)));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VogenLanguage {
    Mandarin,
    Yue,
}

impl VogenLanguage {
    fn prefix(self) -> &'static str {
        match self {
            Self::Mandarin => "man:",
            Self::Yue => "yue:",
        }
    }

    fn models(self) -> anyhow::Result<&'static Models> {
        let models = match self {
            Self::Mandarin => &*MANDARIN,
            Self::Yue => &*YUE,
        };
        models.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
    }

    fn romanize(self, lyrics: &[String]) -> anyhow::Result<Vec<String>> {
        match self {
            Self::Mandarin => Ok(openutau_phonemizers::base::chinese::romanize(lyrics)),
            Self::Yue => romanize_yue(&YUE_TRIE, lyrics),
        }
    }
}

/// Phrases found in the dictionary take its readings, other lyrics stay. C# fails like this
/// when a phrase has more readings than lyrics are left.
fn romanize_yue(trie: &TrieNode, lyrics: &[String]) -> anyhow::Result<Vec<String>> {
    let mut result: Vec<String> = Vec::with_capacity(lyrics.len());
    let mut index = 0;
    while index < lyrics.len() {
        match trie.query(&lyrics[index..]) {
            None => {
                result.push(lyrics[index].clone());
                index += 1;
            }
            Some(readings) => {
                anyhow::ensure!(index + readings.len() <= lyrics.len(), "Destination array was not long enough.");
                result.extend(readings.iter().cloned());
                index += readings.len();
            }
        }
    }
    Ok(result)
}

/// The first 8 UTF-16 units of a lyric, padded with NUL, as the g2p model's letters.
fn letters(lyric: &str) -> Vec<String> {
    let mut units: Vec<u16> = lyric.encode_utf16().take(8).collect();
    units.resize(8, 0);
    units.iter().map(|&unit| char::from_u32(unit as u32).map_or_else(|| "\u{fffd}".to_string(), |c| c.to_string())).collect()
}

/// A slurred group sings as one note from its first note to the end of its last.
fn merge_group(group: &[Note]) -> Note {
    if group.len() == 1 {
        return group[0].clone();
    }
    let first = &group[0];
    let last = &group[group.len() - 1];
    Note {
        lyric: first.lyric.clone(),
        phonetic_hint: first.phonetic_hint.clone(),
        tone: first.tone,
        position: first.position,
        duration: last.position + last.duration - first.position,
        ..Default::default()
    }
}

pub struct VogenPhonemizer {
    language: VogenLanguage,
    part_result: HashMap<i32, Vec<(String, i32)>>,
}

impl VogenPhonemizer {
    pub fn new(language: VogenLanguage) -> Self {
        Self { language, part_result: HashMap::new() }
    }

    fn g2p(&self, lyrics: &[String]) -> anyhow::Result<(usize, Vec<String>)> {
        let letters: Vec<String> = lyrics.iter().flat_map(|lyric| letters(lyric)).collect();
        // ort copies strings as C strings, so the NUL padding goes in as empty strings.
        let letters: Vec<String> = letters.into_iter().map(|l| if l == "\0" { String::new() } else { l }).collect();
        let input = Tensor::from_string_array((vec![lyrics.len(), 8], letters.as_slice()))?.into_dyn();
        self.language.models()?.g2p.run(|session| {
            let outputs = session.run(vec![("letters", input)])?;
            let (shape, phonemes) = outputs[0].try_extract_strings()?;
            let columns = shape.get(1).copied().unwrap_or(0).max(0) as usize;
            Ok((columns, phonemes))
        })
    }

    fn prosody(&self, phs: &[String], ch_ph_counts: &[i64], note_durs_sec: &[f32]) -> anyhow::Result<Vec<f32>> {
        let phs_input = Tensor::from_string_array((vec![phs.len()], phs))?.into_dyn();
        let inputs = vec![
            ("phs", phs_input),
            ("chPhCounts", onnx::tensor(&[ch_ph_counts.len()], ch_ph_counts.to_vec())?),
            ("noteDursSec", onnx::tensor(&[note_durs_sec.len()], note_durs_sec.to_vec())?),
        ];
        self.language.models()?.prosody.run(|session| {
            let outputs = session.run(inputs)?;
            onnx::extract::<f32>(&outputs[0])
        })
    }

    fn process_part(&mut self, notes: &[Note], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        let axis = &ctx.time_axis;
        let lyrics = self.language.romanize(&notes.iter().map(|n| n.lyric.clone()).collect::<Vec<_>>())?;
        let (columns, g2p_phonemes) = self.g2p(&lyrics)?;

        let mut phs = vec![String::new()];
        let mut ch_ph_counts = vec![1i64];
        let mut note_durs_sec = vec![PADDING];
        for (i, note) in notes.iter().enumerate() {
            let mut count = 0;
            for j in 0..4 {
                let phoneme = g2p_phonemes.get(i * columns + j).ok_or_else(|| anyhow::anyhow!("Index was out of range."))?;
                if !phoneme.is_empty() {
                    count += 1;
                    phs.push(format!("{}{phoneme}", self.language.prefix()));
                }
            }
            ch_ph_counts.push(count);
            note_durs_sec.push((axis.ms_between_tick_pos(note.position as f64, note.end() as f64) / 1000.0) as f32);
        }
        phs.push(String::new());
        ch_ph_counts.push(1);
        note_durs_sec.push(PADDING);

        let positions: Vec<f32> = self.prosody(&phs, &ch_ph_counts, &note_durs_sec)?.into_iter().map(|t| t - PADDING).collect();

        let offset_ms = axis.tick_pos_to_ms_pos(notes[0].position as f64);
        let mut index = 1usize;
        let mut note_pos = 0f64;
        for i in 1..ch_ph_counts.len() - 1 {
            let count = ch_ph_counts[i] as usize;
            let mut phonemes = Vec::with_capacity(count);
            for j in index..index + count {
                let position = *positions.get(j).ok_or_else(|| anyhow::anyhow!("Index was out of range."))?;
                let ticks = axis.ticks_between_ms_pos(offset_ms + note_pos * 1000.0, offset_ms + (position * 1000.0) as f64);
                phonemes.push((phs[j].clone(), ticks));
            }
            self.part_result.insert(notes[i - 1].position, phonemes);
            index += count;
            note_pos += note_durs_sec[i] as f64;
        }
        Ok(())
    }
}

impl Phonemizer for VogenPhonemizer {
    fn set_singer(&mut self, _singer: Option<SingerRef>) -> anyhow::Result<()> {
        Ok(())
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        let Some(first) = groups.first() else {
            return Ok(());
        };
        let mut phrase = vec![merge_group(first)];
        for pair in groups.windows(2) {
            let previous_end = pair[0].last().map_or(0, |n| n.end());
            if previous_end != pair[1][0].position {
                self.process_part(&phrase, ctx)?;
                phrase.clear();
            }
            phrase.push(merge_group(&pair[1]));
        }
        self.process_part(&phrase, ctx)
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
        let phonemes = self.part_result.get(&notes[0].position).ok_or_else(|| anyhow::anyhow!("Part result not found"))?;
        Ok(PhonemizerResult { phonemes: phonemes.iter().map(|(phoneme, position)| Phoneme::new(phoneme.clone(), *position)).collect() })
    }

    fn clean_up(&mut self) {
        self.part_result.clear();
    }
}

#[cfg(test)]
mod tests {
    use openutau_core::ustx::{UTempo, UTimeSignature};
    use openutau_core::util::TimeAxis;

    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    fn note(lyric: &str, position: i32, duration: i32) -> Note {
        Note { lyric: lyric.into(), tone: 60, position, duration, ..Default::default() }
    }

    fn context() -> PhonemizerContext {
        let mut time_axis = TimeAxis::default();
        time_axis.build_segments(480, &[UTimeSignature { bar_position: 0, beat_per_bar: 4, beat_unit: 4 }], &[UTempo { position: 0, bpm: 120.0 }]);
        PhonemizerContext { time_axis, ..Default::default() }
    }

    #[test]
    fn letters_are_utf16_units_padded_with_nul() {
        assert_eq!(letters("ni"), strings(&["n", "i", "\0", "\0", "\0", "\0", "\0", "\0"]));
        assert_eq!(letters("abcdefghij").len(), 8);
    }

    #[test]
    fn slurred_group_merges_into_one_note() {
        let merged = merge_group(&[note("a", 0, 480), note("+", 480, 240)]);

        assert_eq!((merged.lyric.as_str(), merged.position, merged.duration), ("a", 0, 720));
    }

    #[test]
    fn yue_romanization_takes_dictionary_phrases() {
        let trie = TrieNode::load_dictionary(&["ch,yue", "香港,hoeng1 gong2"]);

        let romanized = romanize_yue(&trie, &strings(&["香", "港", "a"])).unwrap();

        assert_eq!(romanized, strings(&["hoeng1", "gong2", "a"]));
    }

    #[test]
    fn yue_romanization_fails_when_readings_overrun_the_lyrics() {
        let trie = TrieNode::load_dictionary(&["ch,yue", "香,hoeng1 gong2"]);

        assert!(romanize_yue(&trie, &strings(&["香"])).is_err());
    }

    /// Notes whose lyric starts with "+" join the previous group, as `PhonemizerTestBase` groups them in C#.
    fn phonemize_groups(language: VogenLanguage, notes: &[(&str, i32, i32)]) -> Vec<Vec<(String, i32)>> {
        let mut groups: Vec<Vec<Note>> = Vec::new();
        for &(lyric, position, duration) in notes {
            match groups.last_mut() {
                Some(group) if lyric.starts_with('+') => group.push(note(lyric, position, duration)),
                _ => groups.push(vec![note(lyric, position, duration)]),
            }
        }
        let mut phonemizer = VogenPhonemizer::new(language);
        let ctx = context();
        phonemizer.set_up(&groups, &ctx).unwrap();
        groups
            .iter()
            .map(|group| {
                let result = phonemizer.process(group, None, None, None, None, &[], &ctx).unwrap();
                result.phonemes.into_iter().map(|p| (p.phoneme, p.position)).collect()
            })
            .collect()
    }

    fn expected(groups: &[&[(&str, i32)]]) -> Vec<Vec<(String, i32)>> {
        groups.iter().map(|group| group.iter().map(|&(p, pos)| (p.to_string(), pos)).collect()).collect()
    }

    /// Expectations printed by the C# `VogenMandarinPhonemizer`/`VogenYuePhonemizer` at 120 BPM, 480 ticks per beat.
    #[test]
    fn mandarin_matches_csharp_oracle() {
        let cases: &[(&[(&str, i32, i32)], &[&[(&str, i32)]])] = &[
            (
                &[("ni", 480, 480), ("hao", 960, 480)],
                &[&[("man:n", -158), ("man:i", 0)], &[("man:h", -148), ("man:aw", 0), ("man:uw", 262)]],
            ),
            (
                &[("你", 0, 480), ("好", 480, 480), ("世", 960, 480), ("界", 1440, 960)],
                &[
                    &[("man:n", -158), ("man:i", 0)],
                    &[("man:h", -148), ("man:aw", 0), ("man:uw", 203)],
                    &[("man:sh", -181), ("man:ir", 0)],
                    &[("man:j", -128), ("man:y", 0), ("man:ae", 103)],
                ],
            ),
            (
                &[("wo", 0, 240), ("ai", 240, 480), ("+", 720, 240), ("ni", 960, 480), ("zhong", 1440, 360), ("guo", 1800, 600)],
                &[
                    &[("man:w", -107), ("man:oa", 92)],
                    &[("man:ay", 0), ("man:iy", 404)],
                    &[("man:n", -158), ("man:i", 0)],
                    &[("man:zh", -117), ("man:og", 0), ("man:ngq", 138)],
                    &[("man:g", -115), ("man:w", 0), ("man:oa", 225)],
                ],
            ),
            (
                &[("ni", 0, 480), ("hao", 480, 480), ("zai", 1440, 480), ("jian", 1920, 720)],
                &[
                    &[("man:n", -158), ("man:i", 0)],
                    &[("man:h", -148), ("man:aw", 0), ("man:uw", 262)],
                    &[("man:z", -126), ("man:ay", 0), ("man:iy", 192)],
                    &[("man:j", -128), ("man:y", 0), ("man:aed", 103), ("man:nq", 416)],
                ],
            ),
            (
                &[("我", 240, 240), ("们", 480, 360), ("是", 840, 120), ("好", 960, 480), ("朋", 1440, 240), ("友", 1680, 480), ("+", 2160, 240), ("啊", 2400, 960)],
                &[
                    &[("man:w", -107), ("man:oa", 92)],
                    &[("man:m", -99), ("man:ed", 0), ("man:nq", 138)],
                    &[("man:sh", -176), ("man:ir", 0)],
                    &[("man:h", -48), ("man:aw", 0), ("man:uw", 203)],
                    &[("man:p", -155), ("man:eg", 0), ("man:ngq", 92)],
                    &[("man:y", -45), ("man:ow", 97), ("man:uw", 421)],
                    &[("man:a", 0)],
                ],
            ),
            (
                &[("长", 0, 480), ("大", 480, 480), ("xing", 960, 240), ("行", 1200, 480), ("le", 1680, 300)],
                &[
                    &[("man:zh", -117), ("man:ag", 0), ("man:ngq", 185)],
                    &[("man:d", -107), ("man:a", 0)],
                    &[("man:x", -186), ("man:ig", 0), ("man:ngq", 92)],
                    &[("man:x", -121), ("man:ig", 0), ("man:ngq", 185)],
                    &[("man:l", -120), ("man:wj", 0), ("man:e", 36)],
                ],
            ),
        ];

        for (notes, groups) in cases {
            assert_eq!(phonemize_groups(VogenLanguage::Mandarin, notes), expected(groups), "{notes:?}");
        }
    }

    #[test]
    fn yue_matches_csharp_oracle() {
        let cases: &[(&[(&str, i32, i32)], &[&[(&str, i32)]])] = &[
            (
                &[("nei5", 480, 480), ("hou2", 960, 480)],
                &[&[("yue:n", -119), ("yue:ej", 0), ("yue:ij", 168)], &[("yue:h", -118), ("yue:ow", 0), ("yue:uw", 208)]],
            ),
            (
                &[("香", 0, 480), ("港", 480, 480), ("你", 960, 480), ("好", 1440, 480)],
                &[
                    &[("yue:h", -118), ("yue:oeg", 0), ("yue:ngq", 157)],
                    &[("yue:g", -105), ("yue:og", 0), ("yue:ngq", 157)],
                    &[("yue:n", -119), ("yue:ej", 0), ("yue:ij", 168)],
                    &[("yue:h", -118), ("yue:ow", 0), ("yue:uw", 208)],
                ],
            ),
            (
                &[("我", 0, 360), ("哋", 360, 360), ("+", 720, 240), ("食", 960, 480), ("飯", 1920, 480), ("啦", 2400, 720)],
                &[
                    &[("yue:ng", -115), ("yue:o", 0)],
                    &[("yue:d", -91), ("yue:ej", 0), ("yue:ij", 261)],
                    &[("yue:s", -176), ("yue:ig", 0), ("yue:kq", 289)],
                    &[("yue:f", -125), ("yue:aad", 0), ("yue:nq", 173)],
                    &[("yue:l", -104), ("yue:aa", 0)],
                ],
            ),
            (
                &[("ngo5", 0, 240), ("oi3", 240, 480), ("nei5", 720, 480), ("gwong2", 1200, 360), ("dung1", 1560, 240), ("+", 1800, 240), ("waa2", 2040, 600)],
                &[
                    &[("yue:ng", -115), ("yue:o", 0)],
                    &[("yue:oj", 0), ("yue:ij", 168)],
                    &[("yue:n", -119), ("yue:ej", 0), ("yue:ij", 168)],
                    &[("yue:g", -105), ("yue:w", 0), ("yue:w", -71), ("yue:ngq", 118)],
                    &[("yue:d", -91), ("yue:ug", 0), ("yue:ngq", 157)],
                    &[("yue:w", -71), ("yue:aa", 134)],
                ],
            ),
            (
                &[("廣", 0, 480), ("東", 480, 480), ("waa2", 960, 480), ("香", 1920, 240), ("港", 2160, 480)],
                &[
                    &[("yue:g", -105), ("yue:w", 0), ("yue:og", 95), ("yue:ngq", 157)],
                    &[("yue:d", -91), ("yue:ug", 0), ("yue:ngq", 157)],
                    &[("yue:w", -71), ("yue:aa", 109)],
                    &[("yue:h", -118), ("yue:oeg", 0), ("yue:ngq", 78)],
                    &[("yue:g", -76), ("yue:og", 0), ("yue:ngq", 164)],
                ],
            ),
        ];

        for (notes, groups) in cases {
            assert_eq!(phonemize_groups(VogenLanguage::Yue, notes), expected(groups), "{notes:?}");
        }
    }

    #[test]
    fn missing_result_fails() {
        let mut phonemizer = VogenPhonemizer::new(VogenLanguage::Mandarin);

        let error = phonemizer.process(&[note("a", 0, 1)], None, None, None, None, &[], &context()).unwrap_err();

        assert_eq!(error.to_string(), "Part result not found");
    }
}
