//! The DiffSinger phonemizers (`OpenUtau.Core/DiffSinger/Phonemizers`).

mod base;
mod language_g2p;
mod rhythmizer;

use std::sync::Arc;

use openutau_core::api::{Note, Phoneme, PhonemizerFactory, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use openutau_phonemizers::base::machine_learning::PartResults;

pub use base::DiffSingerPhonemizer;
pub use language_g2p::{romanize_kana, FinnishG2p, RuleBasedFilipinoG2p};
pub use rhythmizer::DiffSingerRhythmizerPhonemizer;

/// `MachineLearningPhonemizer`'s state between `SetUp` and `Process`. The port in
/// openutau-phonemizers keeps its results private, and the English+ and Korean phonemizers need them.
#[derive(Default)]
struct PartDriver {
    results: PartResults,
    last_error: Option<String>,
}

impl PartDriver {
    fn reset(&mut self) {
        *self = PartDriver::default();
    }

    /// Runs `process_part` over every phrase; a failing phrase is logged and remembered as the
    /// cause reported for its notes.
    fn process_phrases(
        &mut self,
        groups: &[Vec<Note>],
        mut process_part: impl FnMut(&[Vec<Note>], &mut PartResults) -> anyhow::Result<()>,
    ) {
        for phrase in connected_phrases(groups) {
            if let Err(e) = process_part(phrase, &mut self.results) {
                let lyrics: Vec<&str> = phrase.iter().map(|g| g[0].lyric.as_str()).collect();
                log::error!("Failed to phonemize sentence {}: {e:#}", lyrics.join(" "));
                self.last_error = Some(format!("{e:#}"));
            }
        }
    }

    /// `MachineLearningPhonemizer.Process`.
    fn result(&self, notes: &[Note]) -> anyhow::Result<PhonemizerResult> {
        let position = notes[0].position;
        if let Some(lyric) = self.results.unrecognized_lyrics.get(&position) {
            if lyric.is_empty() {
                anyhow::bail!("Phoneme not found for this note");
            }
            anyhow::bail!("Unrecognized phoneme \"{lyric}\"");
        }
        let Some(phonemes) = self.results.phonemes.get(&position) else {
            match &self.last_error {
                Some(cause) => anyhow::bail!("Phonemizer failed to process. {cause}"),
                None => anyhow::bail!("Part result not found"),
            }
        };
        Ok(PhonemizerResult { phonemes: phonemes.iter().map(|(alias, tick)| Phoneme::new(alias.clone(), *tick)).collect() })
    }
}

/// Splits the groups where a group does not end where the next one starts.
fn connected_phrases(groups: &[Vec<Note>]) -> Vec<&[Vec<Note>]> {
    let mut phrases = Vec::new();
    let mut phrase_start = 0;
    for i in 1..groups.len() {
        let connected = groups[i - 1].last().is_some_and(|n| n.end() == groups[i][0].position);
        if !connected {
            phrases.push(&groups[phrase_start..i]);
            phrase_start = i;
        }
    }
    if !groups.is_empty() {
        phrases.push(&groups[phrase_start..]);
    }
    phrases
}

/// `MachineLearningPhonemizer.ChangeLyric` for every group.
fn with_lead_lyrics(groups: &[Vec<Note>], lyrics: Vec<String>) -> Vec<Vec<Note>> {
    groups
        .iter()
        .zip(lyrics)
        .map(|(group, lyric)| {
            let mut group = group.clone();
            group[0].lyric = lyric;
            group
        })
        .collect()
}

/// Positions of phonemes whose durations, scaled by `ratio`, end at `end_pos`.
fn stretch(durations: &[f64], ratio: f64, end_pos: f64) -> Vec<f64> {
    let start_pos = end_pos - durations.iter().sum::<f64>() * ratio;
    let mut position = start_pos;
    let mut positions = Vec::with_capacity(durations.len());
    for duration in durations {
        positions.push(position);
        position += duration * ratio;
    }
    positions
}

/// C# compares singers by reference.
fn is_same_singer(a: &Option<SingerRef>, b: &Option<SingerRef>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::as_ptr(a) as *const () == Arc::as_ptr(b) as *const (),
        (None, None) => true,
        _ => false,
    }
}

/// `GetLangCode` of the DiffSinger phonemizer with this C# type name or class name, for the
/// piano roll's `DiffSingerLangCodeHide`; None for others and for those without a code.
pub fn lang_code(class_name: &str) -> Option<&'static str> {
    let class_name = class_name.strip_prefix("OpenUtau.Core.DiffSinger.").unwrap_or(class_name);
    base::LANGUAGES.iter().find(|language| language.class_name == class_name).map(|language| language.code).filter(|code| !code.is_empty())
}

/// The factories of every DiffSinger phonemizer, with the C# type names as ids.
pub fn factories() -> Vec<PhonemizerFactory> {
    let mut factories: Vec<PhonemizerFactory> = base::LANGUAGES
        .iter()
        .map(|language| {
            PhonemizerFactory::new(
                &format!("OpenUtau.Core.DiffSinger.{}", language.class_name),
                language.name,
                language.tag,
                language.author,
                language.language,
                move || Box::new(DiffSingerPhonemizer::new(language)),
            )
        })
        .collect();
    factories.push(PhonemizerFactory::new(
        "OpenUtau.Core.DiffSinger.DiffSingerRhythmizerPhonemizer",
        "DiffSinger Rhythmizer Phonemizer",
        "DIFFS RHY",
        "",
        "ZH",
        || Box::new(DiffSingerRhythmizerPhonemizer::default()),
    ));
    factories
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(lyric: &str, position: i32, duration: i32) -> Note {
        Note { lyric: lyric.into(), position, duration, ..Default::default() }
    }

    #[test]
    fn phrases_split_where_a_group_does_not_touch_the_next() {
        let groups = vec![
            vec![note("a", 0, 480)],
            vec![note("b", 480, 240), note("+", 720, 240)],
            vec![note("c", 1000, 480)],
            vec![note("d", 1480, 480)],
        ];

        let lengths: Vec<usize> = connected_phrases(&groups).iter().map(|p| p.len()).collect();

        assert_eq!(lengths, [2, 2]);
    }

    #[test]
    fn the_language_code_comes_from_the_phonemizer_type_and_is_none_without_one() {
        assert_eq!(lang_code("OpenUtau.Core.DiffSinger.DiffSingerARPAPlusEnglishPhonemizer"), Some("en"));
        assert_eq!(lang_code("OpenUtau.Core.DiffSinger.DiffSingerPhonemizer"), None);
        assert_eq!(lang_code("OpenUtau.Plugin.Builtin.JapaneseVCVPhonemizer"), None);
    }

    #[test]
    fn no_groups_make_no_phrases() {
        assert!(connected_phrases(&[]).is_empty());
    }

    #[test]
    fn stretch_ends_the_scaled_durations_at_the_end_position() {
        assert_eq!(stretch(&[1.0, 2.0, 3.0], 10.0, 100.0), [40.0, 50.0, 70.0]);
    }

    #[test]
    fn an_unrecognized_lyric_fails_its_note() {
        let mut driver = PartDriver::default();
        driver.results.unrecognized_lyrics.insert(0, "xyz".into());
        driver.results.unrecognized_lyrics.insert(480, String::new());

        let unrecognized = driver.result(&[note("xyz", 0, 480)]).unwrap_err().to_string();
        let empty = driver.result(&[note("", 480, 480)]).unwrap_err().to_string();

        assert_eq!(unrecognized, "Unrecognized phoneme \"xyz\"");
        assert_eq!(empty, "Phoneme not found for this note");
    }

    #[test]
    fn a_missing_result_reports_the_last_phrase_error() {
        let mut driver = PartDriver::default();
        let groups = vec![vec![note("a", 0, 480)]];

        driver.process_phrases(&groups, |_, _| anyhow::bail!("model failed"));

        assert_eq!(driver.result(&groups[0]).unwrap_err().to_string(), "Phonemizer failed to process. model failed");
    }

    #[test]
    fn every_csharp_diffsinger_phonemizer_is_registered() {
        let ids: Vec<String> = factories().iter().map(|f| f.id.clone()).collect();

        assert_eq!(
            ids,
            [
                "OpenUtau.Core.DiffSinger.DiffSingerPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerARPAPlusEnglishPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerChinesePhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerEnglishPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerFilipinoPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerFinnishPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerFrenchMillfeuillePhonemizer",
                "OpenUtau.Core.DiffSinger.DiDiffSingerGermanMarzipanPhonemizerr",
                "OpenUtau.Core.DiffSinger.DiffSingerGermanPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerItalianPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerJapanesePhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerJyutpingPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerKoreanG2PPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerKoreanPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerPortuguesePhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerRuleBasedFilipinoPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerRussianPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerSpanishPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerUkrainianPhonemizer",
                "OpenUtau.Core.DiffSinger.DiffSingerRhythmizerPhonemizer",
            ]
        );
    }

    #[test]
    fn factories_copy_the_phonemizer_attributes() {
        let all = factories();
        let finnish = all.iter().find(|f| f.id.ends_with(".DiffSingerFinnishPhonemizer")).unwrap();
        let korean = all.iter().find(|f| f.id.ends_with(".DiffSingerKoreanPhonemizer")).unwrap();

        assert_eq!(
            (finnish.name.as_str(), finnish.tag.as_str(), finnish.author.as_str(), finnish.language.as_str()),
            ("DiffSinger Finnish Phonemizer", "DIFFS FI", "Superbox", "FI")
        );
        assert_eq!(
            (korean.name.as_str(), korean.tag.as_str(), korean.author.as_str(), korean.language.as_str()),
            ("DiffSinger Korean Phonemizer", "DIFFS KO", "EX3", "KO")
        );
    }
}
