//! `VoicevoxPhonemizer` and `Voicevox.SimpleVoicevoxPhonemizer`.

use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{Singer, SingerRef};
use openutau_phonemizers::base::machine_learning::{MachineLearning, MachineLearningPhonemizer, PartResults};
use unicode_normalization::UnicodeNormalization;

use crate::client::VoicevoxError;
use crate::config::VoicevoxConfig;
use crate::singer::VoicevoxSinger;
use crate::utils::{self, VoicevoxNote, VoicevoxSynthParams, DEFAULT_ID, FPS, PHONEME_LIST};

fn as_voicevox(singer: &SingerRef) -> Option<&VoicevoxSinger> {
    singer.as_any().downcast_ref::<VoicevoxSinger>()
}

/// Times the phonemes with the engine's frame query, one phrase at a time.
#[derive(Default)]
pub struct VoicevoxTiming {
    singer: Option<SingerRef>,
    config: Option<VoicevoxConfig>,
}

impl VoicevoxTiming {
    fn voice_base(config: &VoicevoxConfig, vq_main: &utils::VoicevoxQueryMain) -> anyhow::Result<VoicevoxSynthParams> {
        let Some(base_styles) = &config.base_singer_style else {
            return utils::voice_base(vq_main, DEFAULT_ID);
        };
        let mut vs_params = VoicevoxSynthParams::default();
        for (name, style) in base_styles {
            if *name != config.base_singer_name {
                return utils::voice_base(vq_main, DEFAULT_ID);
            }
            vs_params = utils::voice_base(vq_main, &style.id.to_string())?;
            if style.name == config.base_singer_style_name {
                break;
            }
        }
        Ok(vs_params)
    }
}

impl MachineLearning for VoicevoxTiming {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer.filter(|s| as_voicevox(s).is_some());
        Ok(())
    }

    fn process_part(&mut self, phrase: &[Vec<Note>], ctx: &PhonemizerContext, results: &mut PartResults) -> anyhow::Result<()> {
        let config = self.config.as_ref().ok_or_else(|| VoicevoxError::new("VOICEVOX singer is not loaded."))?;
        let axis = &ctx.time_axis;
        let v_notes: Vec<VoicevoxNote> = phrase
            .iter()
            .map(|group| {
                let note = &group[0];
                let position_ms = axis.tick_pos_to_ms_pos(note.position as f64);
                VoicevoxNote {
                    lyric: utils::engine_lyric(&note.lyric),
                    position_ms,
                    duration_ms: axis.tick_pos_to_ms_pos(note.end() as f64) - position_ms,
                    tone: note.tone + note.phoneme_attributes.first().and_then(|a| a.tone_shift).unwrap_or(0),
                }
            })
            .collect();
        let vq_main = utils::note_groups_to_vquery(&v_notes, false);
        let vs_params = Self::voice_base(config, &vq_main)?;

        let mut engine_phonemes = vs_params.phonemes.into_iter();
        for note in &vq_main.notes {
            if note.vqnindex < 0 {
                engine_phonemes.next();
                continue;
            }
            let note_position = phrase[note.vqnindex as usize][0].position;
            let mut phonemes = Vec::new();
            for current in engine_phonemes.by_ref() {
                if PHONEME_LIST.vowels.contains(&current.phoneme.as_str()) {
                    phonemes.push((current.phoneme, 0));
                    break;
                }
                if PHONEME_LIST.consonants.contains(&current.phoneme.as_str()) {
                    let consonant_ms = (current.frame_length as f64 / FPS) * 1000.0;
                    let consonant_start = axis.ms_pos_to_tick_pos(axis.tick_pos_to_ms_pos(note_position as f64) - consonant_ms);
                    phonemes.push((current.phoneme, consonant_start - note_position));
                }
            }
            results.phonemes.insert(note_position, phonemes);
        }
        Ok(())
    }
}

/// `VoicevoxPhonemizer`. Checks the singer and its config before the phrases are timed.
pub struct VoicevoxPhonemizer(MachineLearningPhonemizer<VoicevoxTiming>);

impl Default for VoicevoxPhonemizer {
    fn default() -> Self {
        Self(MachineLearningPhonemizer::new(VoicevoxTiming::default()))
    }
}

impl Phonemizer for VoicevoxPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.0.set_singer(singer)
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        let singer = self.0.inner.singer.clone().ok_or_else(|| VoicevoxError::new("Singer is not a VOICEVOX singer."))?;
        let singer = as_voicevox(&singer).expect("set_singer keeps VOICEVOX singers only");
        if singer.voicevox_config().is_none() {
            // The engine may have started after OpenUtau; the client's cooldown keeps this cheap while it is down.
            singer.reload();
        }
        let config = singer
            .voicevox_config()
            .ok_or_else(|| VoicevoxError::new("Could not connect to the VOICEVOX engine. Please start the engine."))?;
        self.0.inner.config = Some(config);
        self.0.set_up(groups, ctx)
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        self.0.process(notes, prev, next, prev_neighbour, next_neighbour, prevs, ctx)
    }

    fn clean_up(&mut self) {
        self.0.clean_up();
    }
}

/// Loads the lyric dictionary next to a VOICEVOX singer's folder into the shared table.
fn load_dictionary_of(singer: &Option<SingerRef>) {
    if let Some(singer) = singer.as_ref().and_then(as_voicevox) {
        utils::loaddic(&singer.location_path());
    }
}

/// `Voicevox.SimpleVoicevoxPhonemizer`: kana, pause and dictionary lyrics as they are.
#[derive(Default)]
pub struct SimpleVoicevoxPhonemizer;

impl Phonemizer for SimpleVoicevoxPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        load_dictionary_of(&singer);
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
        let mut phonemes = Vec::new();
        for note in notes {
            let normalized: String = note.lyric.nfc().collect();
            let parts: Vec<&str> = normalized.split(' ').collect();
            let lyric = if parts.len() > 1 { parts[1] } else { normalized.as_str() };
            if utils::is_syllable_vowel_extension_note(lyric) {
                continue;
            }
            let phoneme = if let Some(pau) = utils::try_get_pau(lyric) {
                pau.to_string()
            } else if utils::is_kana(lyric) {
                lyric.to_string()
            } else {
                let dic = utils::DIC.read();
                if !dic.is_dic(lyric) {
                    anyhow::bail!("Unrecognized lyric \"{lyric}\"");
                }
                dic.lyric_to_dic(lyric)
            };
            phonemes.push(Phoneme::new(phoneme, 0));
        }
        Ok(PhonemizerResult { phonemes })
    }
}

/// `SimpleVoicevoxENtoJAPhonemizer` as the builtin crate ports it, plus the C# `SetSinger` step
/// that crate cannot take without depending on this one: loading the VOICEVOX lyric dictionary.
pub struct SimpleVoicevoxEnToJaPhonemizer(Box<dyn Phonemizer>);

impl Default for SimpleVoicevoxEnToJaPhonemizer {
    fn default() -> Self {
        Self(Box::new(openutau_phonemizers::builtin::simple_voicevox_en_to_ja::simple_voicevox_en_to_ja_phonemizer()))
    }
}

impl Phonemizer for SimpleVoicevoxEnToJaPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        load_dictionary_of(&singer);
        self.0.set_singer(singer)
    }

    fn legacy_mapping(&self) -> bool {
        self.0.legacy_mapping()
    }

    fn set_up(&mut self, notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.0.set_up(notes, ctx)
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        self.0.process(notes, prev, next, prev_neighbour, next_neighbour, prevs, ctx)
    }

    fn clean_up(&mut self) {
        self.0.clean_up();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(lyric: &str) -> Note {
        Note { lyric: lyric.into(), tone: 60, position: 0, duration: 480, ..Default::default() }
    }

    fn process(phonemizer: &mut dyn Phonemizer, notes: &[Note]) -> anyhow::Result<Vec<String>> {
        let result = phonemizer.process(notes, None, None, None, None, &[], &PhonemizerContext::default())?;
        Ok(result.phonemes.into_iter().map(|p| p.phoneme).collect())
    }

    #[test]
    fn simple_phonemizer_keeps_kana_and_maps_pauses() {
        let mut phonemizer = SimpleVoicevoxPhonemizer;

        let phonemes = process(&mut phonemizer, &[note("か"), note("SP"), note("+"), note("a き")]).unwrap();

        assert_eq!(phonemes, vec!["か", "R", "き"]);
    }

    #[test]
    fn simple_phonemizer_rejects_unknown_lyrics() {
        let error = process(&mut SimpleVoicevoxPhonemizer, &[note("zz")]).unwrap_err();

        assert_eq!(error.to_string(), "Unrecognized lyric \"zz\"");
    }

    #[test]
    fn set_up_without_a_voicevox_singer_fails() {
        let mut phonemizer = VoicevoxPhonemizer::default();
        phonemizer.set_singer(Some(openutau_core::ustx::MissingSinger::create("x"))).unwrap();

        let error = phonemizer.set_up(&[vec![note("か")]], &PhonemizerContext::default()).unwrap_err();

        assert_eq!(error.to_string(), "Singer is not a VOICEVOX singer.");
    }
}
