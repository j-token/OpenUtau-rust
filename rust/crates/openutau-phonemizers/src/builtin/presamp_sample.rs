//! `PresampSamplePhonemizer`, compiled only in debug builds as in C# (`#if DEBUG`).
//!
//! The C# `SetSinger` fills Chinese CVVC vowels, consonants and priorities before reading presamp.ini,
//! but `Presamp.ReadPresampIni` starts with `Reset()`, which replaces them with the Japanese defaults.
//! The port reads the ini directly and gets the same table.

use std::path::Path;
use std::sync::Arc;

use openutau_classic::presamp::Presamp;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use crate::base::{attr_at, mapped_oto};
use crate::util::{round_to_i32, to_lower_invariant};

#[derive(Default)]
pub struct PresampSamplePhonemizer {
    singer: Option<SingerRef>,
    presamp: Option<Presamp>,
}

impl Phonemizer for PresampSamplePhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let same = match (&self.singer, &singer) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(());
        }
        self.singer = singer;
        if let Some(singer) = &self.singer {
            let mut presamp = Presamp::new();
            presamp.read_presamp_ini(Path::new(&singer.location()), singer.text_file_encoding().encoding());
            self.presamp = Some(presamp);
        }
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let singer = self.singer.as_ref().ok_or_else(|| anyhow::anyhow!("no singer"))?;
        let presamp = self.presamp.as_ref().ok_or_else(|| anyhow::anyhow!("presamp not loaded"))?;
        let note = &notes[0];

        let mut lyric = note.lyric.clone();
        for (from, to) in &presamp.replace {
            if *from == lyric {
                lyric = to.clone();
            }
        }
        let consonant = presamp.phoneme_list.get(&lyric).map_or_else(|| lyric.clone(), |p| p.consonant.clone());
        let prev_vowel = prev_neighbour
            .and_then(|prev| presamp.phoneme_list.get(&prev.lyric))
            .map_or_else(|| "-".to_string(), |p| p.vowel.clone());
        let vcpad = &presamp.alias_rules.vcpad;

        let attr0 = attr_at(note, 0);
        let tone = note.tone + attr0.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let color = attr0.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        let find = |alias: &str| mapped_oto(singer, alias, tone, &color);

        if lyric == "-" || to_lower_invariant(&lyric) == "r" {
            let ending = format!("{prev_vowel}{vcpad}R");
            return Ok(PhonemizerResult::simple(find(&ending).map_or(ending, |oto| oto.alias.clone())));
        }
        if let Some(oto) = find(&format!("{prev_vowel}{vcpad}{lyric}")) {
            return Ok(PhonemizerResult::simple(oto.alias.clone()));
        }
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let cv_oto = find(&lyric);
        let mut vc_length = 120;
        if let Some(cv) = &cv_oto {
            let consonant_ms = if cv.overlap < 0.0 { cv.preutter - cv.overlap } else { cv.preutter };
            let stretch = attr0.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
            let stretched = f64::from(ctx.ms_to_tick(consonant_ms)) * stretch;
            vc_length = round_to_i32(f64::from(total_duration / 2).min(stretched));
        }
        let cv_alias = cv_oto.map_or(lyric, |oto| oto.alias.clone());
        if let Some(vc) = find(&format!("{prev_vowel}{vcpad}{consonant}")) {
            return Ok(PhonemizerResult {
                phonemes: vec![Phoneme::new(vc.alias.clone(), -vc_length), Phoneme::new(cv_alias, 0)],
            });
        }
        Ok(PhonemizerResult::simple(cv_alias))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_classic::{voicebank_loader, ClassicSinger, Voicebank};
    use openutau_core::ustx::Singer;

    use crate::test_support::{run_groups_on, single_phoneme_notes};

    /// The default presamp table only knows kana, and oto.ini is read as Shift-JIS.
    fn kana_singer(name: &str, oto_aliases: &[&str]) -> SingerRef {
        voicebank_loader::set_is_test(true);
        let base_path = std::env::temp_dir().join("openutau-phonemizers-tests");
        let dir = base_path.join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("character.txt"), format!("name={name}\r\n")).unwrap();
        let oto: String =
            oto_aliases.iter().enumerate().map(|(i, alias)| format!("{i}.wav={alias},0,0,0,0,0\r\n")).collect();
        std::fs::write(dir.join("oto.ini"), encoding_rs::SHIFT_JIS.encode(&oto).0).unwrap();
        let singer = ClassicSinger::new(Voicebank::new(dir.join("character.txt"), base_path));
        singer.ensure_loaded();
        singer
    }

    fn aliases(singer_name: &str, oto_aliases: &[&str], lyrics: &[&str]) -> Vec<String> {
        let singer = kana_singer(singer_name, oto_aliases);
        let groups = single_phoneme_notes(lyrics, &vec!["C4"; lyrics.len()], &vec![""; lyrics.len()]);
        run_groups_on(&mut PresampSamplePhonemizer::default(), singer, &groups)
    }

    #[test]
    fn whole_vcv_alias_wins_over_a_split() {
        assert_eq!(aliases("presamp_sample_vcv", &["- あ", "a か", "a k", "か"], &["あ", "か"]), ["- あ", "a か"]);
    }

    #[test]
    fn missing_vcv_alias_splits_into_vc_and_cv() {
        assert_eq!(aliases("presamp_sample_split", &["- あ", "a k", "か"], &["あ", "か"]), ["- あ", "a k", "か"]);
    }

    #[test]
    fn rest_lyric_ends_on_the_previous_vowel() {
        assert_eq!(aliases("presamp_sample_rest", &["- あ", "a R"], &["あ", "R"]), ["- あ", "a R"]);
    }
}
