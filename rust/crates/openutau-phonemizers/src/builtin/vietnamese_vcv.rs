//! `VietnameseVCVPhonemizer`: aliases written with a space between the two sounds ("a ba", "a n").

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use super::vietnamese::{
    at, ends_with_any, finals, initials, map_to_pitched_aliases, note_symbols, previous_symbols, previous_tail,
    vowel_lookup, vowels, vowels_and_finals, vowels_and_initials, vowels_and_nasals, CurrentLyric, Timing,
};
use super::vietnamese_cvvc::{adjusted_previous_tail, Features};
use crate::util::{substring, substring_from};

const VOWELS: [&str; 15] = [
    "a=a,à,á,ả,ã,ạ,ă,ằ,ắ,ẳ,ẵ,ặ,A,À,Á,Ả,Ã,Ạ,Ă,Ằ,Ắ,Ẳ,Ẵ,Ặ",
    "A=â,ầ,ấ,ẩ,ẫ,ậ,Â,Ầ,Ấ,Ẩ,Ẫ,Ậ",
    "@=ơ,ờ,ớ,ở,ỡ,ợ,Ơ,Ờ,Ớ,Ở,Ỡ,Ợ,@",
    "i=i,y,ì,í,ỉ,ĩ,ị,ỳ,ý,ỷ,ỹ,ỵ,I,Y,Ì,Í,Ỉ,Ĩ,Ị,Ỳ,Ý,Ỷ,Ỹ,Ỵ",
    "e=e,è,é,ẻ,ẽ,ẹ,E,È,É,Ẻ,Ẽ,Ẹ",
    "E=ê,ề,ế,ể,ễ,ệ,Ê,Ề,Ế,Ể,Ễ,Ệ",
    "o=o,ò,ó,ỏ,õ,ọ,O,Ò,Ó,Ỏ,Õ,Ọ",
    "O=ô,ồ,ố,ổ,ỗ,ộ,Ô,Ồ,Ố,Ổ,Ỗ,Ộ",
    "u=u,ù,ú,ủ,ũ,ụ,U,Ù,Ú,Ủ,Ũ,Ụ",
    "U=ư,ừ,ứ,ử,ữ,ự,Ư,Ừ,Ứ,Ử,Ữ,Ự",
    "m=m,M",
    "n=n,N",
    "ng=g,G",
    "nh=h,H",
    "-=c,C,t,T,-,p,P,R,1,2,3,4,5",
];

static VOWEL_LOOKUP: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| vowel_lookup(&VOWELS));

struct Syllable<'a> {
    lyric: &'a str,
    loi: &'a str,
    len: usize,
    features: Features,
    timing: Timing,
    no_next: bool,
}

impl Syllable<'_> {
    fn sub(&self, start: usize, length: usize) -> String {
        substring(self.loi, start, length)
    }

    fn sub_from(&self, start: usize) -> String {
        substring_from(self.loi, start)
    }

    fn ends_open(&self) -> bool {
        self.no_next && !self.features.has_final_stop
    }
}

/// The note's phonemes after `lead`: "-" at a phrase start, else the previous note's tail sound.
/// C# runs these rules once for the phrase start, which only emits without a previous neighbour, and
/// again for the continuation; `vi_tri` is one variable across both runs, so the first run's changes
/// carry into the second.
fn syllable_phonemes(s: &Syllable, lead: &str, vi_tri: &mut i32, emit: bool, out: &mut Vec<Phoneme>) {
    let f = &s.features;
    let t = &s.timing;
    let len = s.len;
    let has_final_stop = f.has_final_stop;
    let mut push = |phoneme: String, position: i32| {
        if emit {
            out.push(at(phoneme, position));
        }
    };

    if len == 1 {
        let n = vowels_and_initials(s.loi);
        push(format!("{lead} {n}"), 0);
        if s.no_next {
            push(format!("{n} -"), t.end);
        }
    }
    if len == 2 && f.has_initial {
        let n = vowels_and_initials(s.loi);
        let n2 = vowels(&s.sub(1, 1));
        push(format!("{lead} {n}"), 0);
        if s.no_next {
            push(format!("{n2} -"), t.end);
        }
    }
    if len == 2 && !f.has_initial && !has_final_stop {
        let mut v1 = vowels(&s.sub(0, 1));
        let mut v2 = vowels_and_nasals(&s.sub(1, 1));
        if ends_with_any(s.loi, &["ia", "ua", "ưa"]) {
            v2 = "A".to_string();
        }
        if ends_with_any(s.loi, &["oa", "oe"]) {
            v1 = "u".to_string();
        }
        if s.lyric == "ao" || s.lyric == "eo" {
            v2 = "u".to_string();
        }
        let n = if matches!(s.loi, "ôN" | "uN" | "oN") { "m".to_string() } else { v2.clone() };
        push(format!("{lead} {v1}"), 0);
        push(format!("{v1} {v2}"), *vi_tri);
        if s.no_next {
            push(format!("{n} -"), t.end);
        }
    }
    if len == 2 && has_final_stop {
        let v1 = vowels(&s.sub(0, 1));
        let c = s.sub(1, 1).replace('C', "ch");
        push(format!("{lead} {v1}"), 0);
        push(format!("{v1}{c}"), *vi_tri);
    }
    if len == 3 && has_final_stop && !f.has_vvc && !f.has_initial {
        let mut v1 = s.sub(0, 1);
        if s.loi.starts_with("oa") || s.loi.starts_with("oe") {
            v1 = "u".to_string();
        }
        let v1 = vowels(&v1);
        let v2 = vowels(&s.sub(1, 1));
        let vc = vowels(&s.sub_from(1)).replace('C', "ch");
        if f.vi_tri_dai {
            *vi_tri = t.medium;
        }
        push(format!("{lead} {v1}"), 0);
        push(format!("{v1} {v2}"), t.long);
        push(vc, *vi_tri);
    }
    if len == 3 && !f.has_vvc && !f.has_initial {
        let mut v1 = s.sub(0, 1);
        let mut v3 = s.sub_from(2);
        if s.loi.ends_with("uya") {
            v3 = "A".to_string();
        }
        if s.loi.starts_with("oa") || s.loi.starts_with("oe") {
            v1 = "u".to_string();
        }
        let v1 = vowels(&v1);
        let v2 = vowels(&s.sub(1, 1));
        let v3 = vowels_and_nasals(&v3);
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{lead} {v1}"), 0);
        push(format!("{v1} {v2}"), t.long);
        push(format!("{v2} {v3}"), *vi_tri);
        if s.no_next {
            push(format!("{v3} -"), t.end);
        }
    }
    if len == 3 && f.has_vvc && !f.has_initial {
        let v1 = vowels(&s.sub(0, 1));
        let vvc = vowels_and_finals(s.loi);
        let n = finals(&s.sub_from(2));
        push(format!("{lead} {v1}"), 0);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n} -"), t.end);
        }
    }
    if len == 3 && f.has_initial && has_final_stop {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let v2 = s.sub_from(2).replace('C', "ch");
        push(format!("{lead} {c}{v1}"), 0);
        push(format!("{v1}{v2}"), *vi_tri);
    }
    if len == 3 && f.has_initial && !has_final_stop {
        let mut v1 = s.sub(1, 1);
        if ends_with_any(s.loi, &["oa", "oe"]) {
            v1 = "u".to_string();
        }
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&v1);
        let mut v2 = vowels_and_nasals(&s.sub_from(2));
        if ends_with_any(s.loi, &["ia", "ua", "ưa"]) && s.lyric != "qua" {
            v2 = "A".to_string();
        }
        if s.lyric.ends_with("ao") || s.lyric.ends_with("eo") {
            v2 = "u".to_string();
        }
        let n = if ends_with_any(s.loi, &["ôN", "uN", "oN"]) { "m".to_string() } else { v2.clone() };
        push(format!("{lead} {c}{v1}"), 0);
        push(format!("{v1} {v2}"), *vi_tri);
        if s.no_next {
            push(format!("{n} -"), t.end);
        }
    }
    if len == 4 && !f.has_initial && f.has_vvc {
        let v1 = vowels(&s.sub(0, 1));
        let v2 = vowels(&s.sub(1, 1));
        let vvc = vowels_and_finals(&s.sub_from(1));
        let n = finals(&s.sub_from(3));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{lead} {v1}"), 0);
        push(format!("{v1} {v2}"), t.long);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n} -"), t.end);
        }
    }
    if len == 4 && f.has_vvc && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let vvc = vowels_and_finals(&s.sub_from(1));
        let n = finals(&s.sub_from(3));
        push(format!("{lead} {c}{v1}"), 0);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n} -"), t.end);
        }
    }
    let splits_in_three = len == 4 && f.has_initial && !f.has_vvc;
    if splits_in_three && has_final_stop {
        let (mut v1, v2) = (s.sub(1, 1), s.sub(2, 1));
        if format!("{v1}{v2}") == "oa" || format!("{v1}{v2}") == "oe" {
            v1 = "u".to_string();
        }
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&v1);
        let v2 = vowels(&v2);
        let vc = vowels(&s.sub_from(2)).replace('C', "ch");
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{lead} {c}{v1}"), 0);
        push(format!("{v1} {v2}"), t.long);
        push(vc, *vi_tri);
    }
    if splits_in_three && !has_final_stop {
        let (mut v1, v2) = (s.sub(1, 1), s.sub(2, 1));
        let mut v3 = s.sub_from(3);
        if s.loi.ends_with("uya") {
            v3 = "A".to_string();
        }
        if format!("{v1}{v2}") == "oa" || format!("{v1}{v2}") == "oe" {
            v1 = "u".to_string();
        }
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&v1);
        let v2 = vowels(&v2);
        let v3 = vowels_and_nasals(&v3);
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{lead} {c}{v1}"), 0);
        push(format!("{v1} {v2}"), t.long);
        push(format!("{v2} {v3}"), *vi_tri);
        if s.no_next {
            push(format!("{v3} -"), t.end);
        }
    }
    if len == 5 && f.has_vvc && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let v2 = vowels(&s.sub(2, 1));
        let vvc = vowels_and_finals(&s.sub_from(2));
        let n = finals(&s.sub_from(4));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{lead} {c}{v1}"), 0);
        push(format!("{v1} {v2}"), t.long);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n} -"), t.end);
        }
    }
}

fn breath_phonemes(s: &Syllable, previous_tail: Option<&str>, out: &mut Vec<Phoneme>) {
    let number = Some(s.sub_from(5)).filter(|n| !n.is_empty()).unwrap_or_else(|| "1".to_string());
    if let Some(vow) = previous_tail.filter(|vow| *vow != "-") {
        out.push(at(format!("{vow} -"), -60));
    }
    out.push(at(format!("breath{number}"), 0));
}

#[derive(Default)]
pub struct VietnameseVcvPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for VietnameseVcvPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn legacy_mapping(&self) -> bool {
        true
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            return Ok(PhonemizerResult::simple(hint));
        }
        let singer = self.singer.as_ref().ok_or_else(|| anyhow::anyhow!("no singer"))?;
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let current = CurrentLyric::new(&note.lyric, &note_symbols("Z"));
        // C# assigns a "?"-prefixed lyric to a phoneme variable it never returns.
        if current.lyric.starts_with('?') {
            return Ok(PhonemizerResult::default());
        }
        let features = Features::new(&current);
        let timing = Timing::new(total_duration, 8);
        let mut vi_tri = features.vowel_end_position(&current.symbols, &timing);
        let syllable = Syllable {
            lyric: &current.lyric,
            loi: &current.symbols,
            len: current.len(),
            features,
            timing,
            no_next: next_neighbour.is_none() && note.lyric != "R",
        };
        let is_breath = current.lyric.starts_with("breath");

        let mut phonemes = Vec::new();
        syllable_phonemes(&syllable, "-", &mut vi_tri, prev_neighbour.is_none(), &mut phonemes);
        if is_breath && prev_neighbour.is_none() {
            breath_phonemes(&syllable, None, &mut phonemes);
        }
        if let Some(prev) = prev_neighbour {
            if let Some(vow) = previous_tail(prev, &VOWEL_LOOKUP) {
                let pr = previous_symbols(&prev.lyric, "Z");
                let mut vow = adjusted_previous_tail(vow, &pr);
                if pr.ends_with('C') {
                    vow = "-".to_string();
                }
                syllable_phonemes(&syllable, &vow, &mut vi_tri, true, &mut phonemes);
                if is_breath {
                    breath_phonemes(&syllable, Some(&vow), &mut phonemes);
                }
            }
        }
        map_to_pitched_aliases(&mut phonemes, notes, prevs, singer, ctx);
        Ok(PhonemizerResult { phonemes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::vietnamese::test_singer::{ending_phoneme, leading_phoneme};
    use crate::test_support::{run_groups_on, single_phoneme_notes, TestSinger};

    #[test]
    fn leading_phoneme_uses_the_shifted_note_pitch_without_a_previous_note() {
        assert_eq!(leading_phoneme(&mut VietnameseVcvPhonemizer::default(), false), "pitch-75");
    }

    #[test]
    fn leading_phoneme_uses_the_shifted_previous_note_pitch() {
        assert_eq!(leading_phoneme(&mut VietnameseVcvPhonemizer::default(), true), "pitch-63");
    }

    #[test]
    fn ending_phoneme_uses_the_extender_pitch() {
        assert_eq!(ending_phoneme(&mut VietnameseVcvPhonemizer::default()), "pitch-84");
    }

    #[test]
    fn vcv_aliases_join_the_previous_tail_with_a_space() {
        let singer = TestSinger::temp("vie_vcv", &[]);
        let groups = single_phoneme_notes(&["ba", "hát"], &["C4"; 2], &[""; 2]);

        let aliases = run_groups_on(&mut VietnameseVcvPhonemizer::default(), singer, &groups);

        assert_eq!(aliases, ["- ba", "a ha", "at"]);
    }
}
