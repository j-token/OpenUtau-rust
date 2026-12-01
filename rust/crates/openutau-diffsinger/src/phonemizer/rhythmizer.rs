//! `DiffSingerRhythmizerPhonemizer`: a standalone timing model (a "rhythmizer" package) times
//! Mandarin phonemes from a pinyin dictionary.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{anyhow, bail};
use openutau_core::api::{Note, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use openutau_core::util::path_manager::PathManager;
use openutau_ml::onnx::OnnxRunnerChoice;
use openutau_phonemizers::base::chinese;
use openutau_phonemizers::base::machine_learning::PartResults;

use super::{is_same_singer, stretch, with_lead_lyrics, PartDriver};
use crate::config::{parse_rhythmizer_name, DsRhythmizerConfig};
use crate::tensor::{NamedTensor, OnnxModel};
use crate::utils;

pub const DEFAULT_RHYTHMIZER: &str = "rhythmizer_zh_opencpop_strict";

/// Padding before the first note of a phrase for its leading consonants, in seconds.
const PADDING_S: f32 = 0.5;

/// `DsRhythmizer`: a rhythmizer package folder.
struct DsRhythmizer {
    phone_dict: HashMap<String, Vec<String>>,
    phonemes: Vec<String>,
    model: OnnxModel,
}

impl DsRhythmizer {
    fn load(location: &Path) -> anyhow::Result<DsRhythmizer> {
        let config = DsRhythmizerConfig::parse(&utils::read_utf8(&location.join("vocoder.yaml"))?)?;
        let phone_dict = load_phone_dict(&location.join("dsdict.txt"))?;
        let Some(phonemes_file) = &config.phonemes else {
            bail!("Configuration key \"phonemes\" is null.");
        };
        let phonemes = utils::read_all_lines(&utils::read_utf8(&location.join(phonemes_file))?)
            .into_iter()
            .map(String::from)
            .collect();
        let Some(model_file) = &config.model else {
            bail!("Configuration key \"model\" is null.");
        };
        let model = OnnxModel::from_file(&location.join(model_file), OnnxRunnerChoice::Cpu)?;
        Ok(DsRhythmizer { phone_dict, phonemes, model })
    }

    fn token(&self, phoneme: &str) -> Option<i64> {
        self.phonemes.iter().position(|p| p == phoneme).map(|index| index as i64)
    }
}

/// `pinyin<TAB>phoneme phoneme...` per line; a missing file is an empty dictionary.
fn load_phone_dict(path: &Path) -> anyhow::Result<HashMap<String, Vec<String>>> {
    let mut phone_dict = HashMap::new();
    if !path.is_file() {
        return Ok(phone_dict);
    }
    let text = utils::read_utf8(path)?;
    for line in utils::read_all_lines(&text) {
        let mut elements = line.split('\t');
        let pinyin = elements.next().unwrap_or_default().trim();
        let Some(phonemes) = elements.next() else {
            bail!("Line \"{line}\" of {} has no phonemes.", path.display());
        };
        if phone_dict.contains_key(pinyin) {
            bail!("An item with the same key has already been added. Key: {pinyin}");
        }
        phone_dict.insert(pinyin.to_string(), phonemes.trim().split(' ').map(String::from).collect());
    }
    Ok(phone_dict)
}

/// The rhythmizer packed in the voicebank, else the dependency that `dsrhythmizer.yaml` names, else
/// the default one.
fn load_rhythmizer(singer: &SingerRef) -> anyhow::Result<DsRhythmizer> {
    let location = Path::new(&singer.location()).to_path_buf();
    let packed = location.join("rhythmizer");
    if packed.is_dir() {
        return DsRhythmizer::load(&packed);
    }
    let yaml_path = location.join("dsrhythmizer.yaml");
    let name = if yaml_path.is_file() {
        let bytes = std::fs::read(&yaml_path)?;
        let (text, _, _) = singer.text_file_encoding().encoding().decode(&bytes);
        parse_rhythmizer_name(&text, DEFAULT_RHYTHMIZER)?
            .ok_or_else(|| anyhow!("\"rhythmizer\" is null in {}", yaml_path.display()))?
    } else {
        DEFAULT_RHYTHMIZER.to_string()
    };
    DsRhythmizer::load(&PathManager::inst().dependency_path().join(name))
}

#[derive(Default)]
pub struct DiffSingerRhythmizerPhonemizer {
    singer: Option<SingerRef>,
    rhythmizer: Option<DsRhythmizer>,
    driver: PartDriver,
}

impl DiffSingerRhythmizerPhonemizer {
    /// `ProcessPart`. A slur note joins the lyric note before it, so a short slur does not shorten
    /// the consonants.
    fn process_part(
        rhythmizer: &DsRhythmizer,
        phrase: &[Vec<Note>],
        ctx: &PhonemizerContext,
        results: &mut PartResults,
    ) -> anyhow::Result<()> {
        let mut phonemes = vec!["SP".to_string()];
        let mut midi = vec![0i64];
        // The length of the parent note of each phoneme, in seconds.
        let mut midi_dur = vec![PADDING_S];
        let mut is_slur = vec![false];
        let mut note_ph_index = vec![1usize];
        // (index of the phoneme aligned to a note, position of the note in seconds)
        let mut align_points: Vec<(usize, f64)> = Vec::new();

        for group in phrase {
            let lead = &group[0];
            let note_phonemes: Vec<String> = match &lead.phonetic_hint {
                Some(hint) => hint.split(' ').map(String::from).collect(),
                None => {
                    if let Some(phonemes) = rhythmizer.phone_dict.get(&lead.lyric) {
                        phonemes.clone()
                    } else if rhythmizer.phonemes.contains(&lead.lyric) {
                        vec![lead.lyric.clone()]
                    } else {
                        results.unrecognized_lyrics.insert(lead.position, lead.lyric.clone());
                        vec!["SP".to_string()]
                    }
                }
            };
            let count = note_phonemes.len();
            is_slur.extend(std::iter::repeat_n(false, count));
            // The vowel of a multi-phoneme syllable is assumed to be its second phoneme.
            let vowel_index = phonemes.len() + usize::from(count > 1);
            align_points.push((vowel_index, ctx.tick_to_ms(lead.position) / 1000.0));
            phonemes.extend(note_phonemes);
            midi.extend(std::iter::repeat_n(lead.tone as i64, count));
            note_ph_index.push(phonemes.len());
            let group_end = group.last().unwrap().end();
            let group_s = ctx.time_axis.ms_between_tick_pos(lead.position as f64, group_end as f64) as f32 / 1000.0;
            midi_dur.extend(std::iter::repeat_n(group_s, count));
        }
        let last_note = phrase.last().and_then(|group| group.last()).expect("phrases are not empty");
        align_points.push((phonemes.len(), ctx.tick_to_ms(last_note.end()) / 1000.0));

        let default_token = rhythmizer.token("SP").unwrap_or(-1);
        let tokens = phonemes
            .iter()
            .map(|phoneme| {
                rhythmizer.token(phoneme).unwrap_or_else(|| {
                    log::warn!("Phoneme \"{phoneme}\" not found in rhythmizer, replacing with SP");
                    default_token
                })
            })
            .collect();
        let inputs = [
            NamedTensor::int64_row("tokens", tokens),
            NamedTensor::int64_row("midi", midi),
            NamedTensor::float_row("midi_dur", midi_dur),
            NamedTensor::bool_row("is_slur", is_slur),
        ];
        let outputs = rhythmizer.model.run(&inputs)?;
        let ph_dur: Vec<f64> = outputs
            .first()
            .ok_or_else(|| anyhow!("The rhythmizer returned no output."))?
            .as_float()?
            .iter()
            .map(|&d| d as f64)
            .collect();
        if ph_dur.len() < phonemes.len() {
            bail!("The rhythmizer returned {} durations for {} phonemes.", ph_dur.len(), phonemes.len());
        }

        // The leading consonants keep their predicted length.
        let mut positions = stretch(&ph_dur[..align_points[0].0], 1.0, align_points[0].1);
        for (current, next) in align_points.iter().zip(&align_points[1..]) {
            let group = &ph_dur[current.0..next.0];
            let ratio = (next.1 - current.1) / group.iter().sum::<f64>();
            positions.extend(stretch(group, ratio, next.1));
        }

        for (group_index, group) in phrase.iter().enumerate() {
            if group[0].lyric.starts_with('+') {
                continue;
            }
            let note_ms = ctx.tick_to_ms(group[0].position);
            let note_phonemes = (note_ph_index[group_index]..note_ph_index[group_index + 1])
                .map(|ph_index| {
                    (phonemes[ph_index].clone(), ctx.time_axis.ticks_between_ms_pos(note_ms, positions[ph_index] * 1000.0))
                })
                .collect();
            results.phonemes.insert(group[0].position, note_phonemes);
        }
        Ok(())
    }
}

impl Phonemizer for DiffSingerRhythmizerPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        if is_same_singer(&self.singer, &singer) {
            return Ok(());
        }
        self.singer = singer.clone();
        let Some(singer) = singer else {
            return Ok(());
        };
        let rhythmizer = load_rhythmizer(&singer).inspect_err(|e| log::error!("Failed to load rhythmizer: {e:#}"))?;
        self.rhythmizer = Some(rhythmizer);
        Ok(())
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.driver.reset();
        if groups.is_empty() {
            return Ok(());
        }
        let lyrics = chinese::romanize(&groups.iter().map(|g| g[0].lyric.clone()).collect::<Vec<_>>());
        let groups = with_lead_lyrics(groups, lyrics);
        let rhythmizer = &self.rhythmizer;
        self.driver.process_phrases(&groups, |phrase, results| match rhythmizer {
            Some(rhythmizer) => Self::process_part(rhythmizer, phrase, ctx, results),
            None => bail!("No rhythmizer is loaded."),
        });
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
        _ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        self.driver.result(notes)
    }

    fn clean_up(&mut self) {
        self.driver.results = PartResults::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_dict_maps_pinyin_to_phonemes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dsdict.txt");
        std::fs::write(&path, "\u{feff}ai\tai\nzhang \t zh ang\n").unwrap();

        let phone_dict = load_phone_dict(&path).unwrap();

        assert_eq!(phone_dict.get("ai"), Some(&vec!["ai".to_string()]));
        assert_eq!(phone_dict.get("zhang"), Some(&vec!["zh".to_string(), "ang".to_string()]));
    }

    #[test]
    fn a_missing_phone_dict_is_empty() {
        let dir = tempfile::tempdir().unwrap();

        assert!(load_phone_dict(&dir.path().join("dsdict.txt")).unwrap().is_empty());
    }

    #[test]
    fn a_repeated_pinyin_fails_the_phone_dict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dsdict.txt");
        std::fs::write(&path, "a\ta\na\tah\n").unwrap();

        let error = load_phone_dict(&path).unwrap_err();

        assert_eq!(error.to_string(), "An item with the same key has already been added. Key: a");
    }
}
