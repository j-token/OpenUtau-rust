//! `CantoneseCVVCPhonemizer` and `CantoneseSyoPhonemizer`: hanzi lyrics become jyutping.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::Context;
use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, UOto};

use super::chinese::ChineseCvvc;
use crate::base::chinese::{romanize_jyutping, RomanizingPhonemizer};
use crate::base::{attr_at, candidate_otos, resolve_attributes};
use crate::pinyin::JYUTPING;
use crate::util::{substring, substring_from, utf16_len};

/// `CantoneseCVVCPhonemizer.Romanize`: every lyric goes through jyutping, not only single hanzi.
fn romanize_all_jyutping(lyrics: &[String]) -> Vec<String> {
    JYUTPING.hanzi_to_pinyin(lyrics)
}

pub fn cantonese_cvvc_phonemizer() -> RomanizingPhonemizer<ChineseCvvc> {
    RomanizingPhonemizer::new(ChineseCvvc::default(), romanize_all_jyutping)
}

static CONSONANTS: Lazy<HashSet<&'static str>> =
    Lazy::new(|| "b,p,m,f,d,t,n,l,g,k,ng,h,gw,kw,w,z,c,s,j".split(',').collect());

/// Final of a syllable to `vowel final`.
static VOWELS: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    "aap=aa p,aat=aa t,aak=aa k,aam=aa m,aan=aa n,aang=aa ng,aai=aa i,aau=aa u,ap=a p,at=a t,ak=a k,am=a m,an=a n,\
     ang=a ng,ai=a i,au=a u,op=o p,ot=o t,ok=o k,om=o m,on=o n,ong=o ng,oi=o i,ou=o u,oet=oe t,oek=oe k,oeng=oe ng,\
     oei=oe i,eot=eo t,eon=eo n,eoi=eo i,ep=e p,et=e t,ek=e k,em=e m,en=e n,eng=e ng,ei=e i,eu=e u,up=u p,ut=u t,\
     uk=uu k,um=um,un=u n,ung=uu ng,ui=u i,yut=yu t,yun=yu n,ip=i p,it=i t,ik=ii k,im=i m,in=i n,ing=ii ng,iu=i u"
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .collect()
});

fn lookup_table(lines: &[&'static str]) -> HashMap<&'static str, &'static str> {
    lines
        .iter()
        .filter_map(|line| line.split_once('='))
        .flat_map(|(originals, substitute)| originals.split(',').map(move |original| (original, substitute)))
        .collect()
}

/// Syllable without its final consonant or falling diphthong, for banks that lack the full syllable.
static SUBSTITUTES: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    lookup_table(&[
        "aap,aat,aak,aam,aan,aang,aai,aau=aa",
        "ap,at,ak,am,an,ang,ai,au=a",
        "op,ot,ok,om,on,ong,oi,ou=o",
        "oet,oek,oen,oeng,oei=oe",
        "eot,eon,eoi=eo",
        "ep,et,ek,em,en,eng,ei,eu=e",
        "uk,ung=uu",
        "up,ut,um,un,ui=u",
        "yut,yun=yu",
        "ik,ing=ii",
        "ip,it,im,in,iu=i",
    ])
});

static FINAL_SUBSTITUTES: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    lookup_table(&["ii ng=i ng", "ii k=i k", "uu k=u k", "uu ng=u ng", "oe t=eo t", "oe i=eo i"])
});

/// After a stop (p, t, k) or at a phrase start the syllable takes its "- " initial alias.
fn starts_after_break(prev_neighbour: Option<&Note>) -> bool {
    prev_neighbour.is_none_or(|prev| prev.lyric.ends_with(['p', 't', 'k']))
}

#[derive(Default)]
pub struct CantoneseSyo {
    singer: Option<SingerRef>,
}

impl CantoneseSyo {
    fn singer(&self) -> anyhow::Result<&SingerRef> {
        self.singer.as_ref().context("Object reference not set to an instance of an object.")
    }

    fn candidate_otos<S: AsRef<str>>(&self, tests: &[S], note: &Note, index: i32, ctx: &PhonemizerContext) -> anyhow::Result<(Vec<Arc<UOto>>, String)> {
        let attr = resolve_attributes(&attr_at(note, index), ctx);
        let otos = candidate_otos(self.singer()?, tests, note.tone + attr.shift, &attr.color, attr.alt);
        Ok((otos, attr.color))
    }

    /// `checkOtoUntilHit`: the first hit, preferring one whose voice color matches.
    fn check_oto_until_hit<S: AsRef<str>>(&self, tests: &[S], note: &Note, ctx: &PhonemizerContext) -> anyhow::Result<Option<Arc<UOto>>> {
        let (otos, color) = self.candidate_otos(tests, note, 0, ctx)?;
        Ok(otos.iter().find(|oto| oto.is_color_match(&color)).or(otos.first()).cloned())
    }

    /// `checkOtoUntilHitFinal`: only a hit whose voice color matches counts.
    fn check_oto_until_hit_final<S: AsRef<str>>(&self, tests: &[S], note: &Note, ctx: &PhonemizerContext) -> anyhow::Result<Option<Arc<UOto>>> {
        let (otos, color) = self.candidate_otos(tests, note, 1, ctx)?;
        Ok(otos.iter().find(|oto| oto.is_color_match(&color)).cloned())
    }
}

impl Phonemizer for CantoneseSyo {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let lyric = note.lyric.as_str();
        let length = utf16_len(lyric);
        let (consonant, vowel) = if length > 2 && CONSONANTS.contains(substring(lyric, 0, 2).as_str()) {
            (substring(lyric, 0, 2), substring_from(lyric, 2))
        } else if length > 1 && CONSONANTS.contains(substring(lyric, 0, 1).as_str()) && lyric != "ng" {
            (substring(lyric, 0, 1), substring_from(lyric, 1))
        } else {
            (String::new(), lyric.to_string())
        };

        let mut phoneme0 = lyric.to_string();
        let fin = format!("{vowel} -");
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let after_break = starts_after_break(prev_neighbour);

        if let Some(&split_final) = VOWELS.get(vowel.as_str()) {
            let length1 = 120.min(total_duration / 2);
            let mut lyrics = vec![lyric.to_string()];
            if let Some(substitute) = SUBSTITUTES.get(vowel.as_str()) {
                lyrics.push(format!("{consonant}{substitute}"));
            }
            if after_break {
                let substitute = lyrics.get(1).context("Index was out of range.")?;
                let tests = [format!("- {lyric}"), format!("- {substitute}"), lyric.to_string(), substitute.clone()];
                if let Some(oto) = self.check_oto_until_hit(&tests, note, ctx)? {
                    phoneme0 = oto.alias.clone();
                }
            } else if let Some(oto) = self.check_oto_until_hit(&lyrics, note, ctx)? {
                phoneme0 = oto.alias.clone();
            }

            let length2 = 60.min(total_duration / 2);
            let has_vowel_ending = self.singer()?.try_get_mapped_oto(&fin, note.tone, None).is_some();
            if next_neighbour.is_none() && has_vowel_ending {
                let phoneme1 = match self.check_oto_until_hit_final(&[&fin], note, ctx)? {
                    Some(oto) => oto.alias.clone(),
                    None => split_final.to_string(),
                };
                return Ok(PhonemizerResult {
                    phonemes: vec![Phoneme::new(phoneme0, 0), Phoneme::new(phoneme1, total_duration - length2)],
                });
            }
            let mut tails = vec![split_final];
            if let Some(&substitute) = FINAL_SUBSTITUTES.get(split_final) {
                tails.push(substitute);
            }
            let Some(tail) = self.check_oto_until_hit_final(&tails, note, ctx)? else {
                return Ok(PhonemizerResult::simple(phoneme0));
            };
            return Ok(PhonemizerResult {
                phonemes: vec![Phoneme::new(phoneme0, 0), Phoneme::new(tail.alias.clone(), total_duration - length1)],
            });
        }

        if next_neighbour.is_none() {
            let length1 = 60.min(total_duration / 2);
            if after_break {
                if let Some(oto) = self.check_oto_until_hit(&[format!("- {lyric}"), lyric.to_string()], note, ctx)? {
                    phoneme0 = oto.alias.clone();
                }
            } else {
                match self.check_oto_until_hit(&[lyric], note, ctx)? {
                    Some(oto) => phoneme0 = oto.alias.clone(),
                    None => return Ok(PhonemizerResult::simple(phoneme0)),
                }
            }
            let Some(tail) = self.check_oto_until_hit_final(&[&fin], note, ctx)? else {
                return Ok(PhonemizerResult::simple(phoneme0));
            };
            return Ok(PhonemizerResult {
                phonemes: vec![Phoneme::new(phoneme0, 0), Phoneme::new(tail.alias.clone(), total_duration - length1)],
            });
        }

        let tests = if after_break { vec![format!("- {lyric}"), lyric.to_string()] } else { vec![lyric.to_string()] };
        match self.check_oto_until_hit(&tests, note, ctx)? {
            Some(oto) => Ok(PhonemizerResult::simple(oto.alias.clone())),
            None => Ok(PhonemizerResult::simple(phoneme0)),
        }
    }
}

pub type CantoneseSyoPhonemizer = RomanizingPhonemizer<CantoneseSyo>;

pub fn cantonese_syo_phonemizer() -> CantoneseSyoPhonemizer {
    RomanizingPhonemizer::new(CantoneseSyo::default(), romanize_jyutping)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{run_groups_on, single_phoneme_notes, TestSinger};

    #[test]
    fn syo_splits_finals_and_ends_open_vowels() {
        let singer = TestSinger::temp("zh_yue_syo", &["- sik", "i k", "faa", "aa -"]);
        let groups = single_phoneme_notes(&["sik", "faa"], &["C4"; 2], &[""; 2]);

        let aliases = run_groups_on(&mut cantonese_syo_phonemizer(), singer, &groups);

        assert_eq!(aliases, ["- sik", "i k", "faa", "aa -"]);
    }

    #[test]
    fn syo_romanizes_single_hanzi_to_jyutping() {
        let singer = TestSinger::temp("zh_yue_syo_hanzi", &["- hoeng", "oe ng"]);
        let groups = single_phoneme_notes(&["香"], &["C4"], &[""]);

        let aliases = run_groups_on(&mut cantonese_syo_phonemizer(), singer, &groups);

        assert_eq!(aliases, ["- hoeng", "oe ng"]);
    }

    #[test]
    fn every_split_final_has_a_substitute_syllable() {
        let missing: Vec<&&str> = VOWELS.keys().filter(|vowel| !SUBSTITUTES.contains_key(*vowel)).collect();

        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn cantonese_cvvc_romanizes_every_lyric() {
        let lyrics: Vec<String> = ["香", "港", "a", "中国"].iter().map(|s| s.to_string()).collect();

        assert_eq!(romanize_all_jyutping(&lyrics), ["hoeng", "gong", "a", "中国"]);
    }
}
