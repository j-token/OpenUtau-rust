//! `VietnameseCVVCPhonemizer`: CV, VV and VC aliases written without a space ("ba", "an", "a n").

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use super::vietnamese::{
    at, ends_with_any, finals, initials, map_to_pitched_aliases, note_symbols, previous_symbols, previous_tail,
    replace_seq, vc_position, vowel_lookup, vowels, vowels_and_finals, vowels_and_initials, CurrentLyric, Timing,
    NASAL_SYMBOLS,
};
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

/// Spelling features of the current note shared by the CVVC and VCV phonemizers.
pub(super) struct Features {
    pub has_vvc: bool,
    pub has_final_stop: bool,
    pub has_initial: bool,
    pub vi_tri_ngan: bool,
    pub vi_tri_dai: bool,
    pub vi_tri_tb: bool,
}

impl Features {
    pub fn new(current: &CurrentLyric) -> Self {
        let loi = current.symbols.as_str();
        let lyric = current.lyric.as_str();
        let vvc_endings = [
            "iên", "iêN", "iêm", "iêt", "iêk", "iêp", "iêu", "yên", "yêN", "yêm", "yêt", "yêk", "yêp", "yêu", "uôn",
            "uôN", "uôm", "uôt", "uôk", "uôi", "ươn", "ươN", "ươm", "ươt", "ươk", "ươp", "ươi",
        ];
        let initials = [
            "b", "C", "d", "f", "g", "h", "k", "K", "l", "m", "n", "N", "J", "r", "s", "t", "T", "Z", "v", "w", "z", "p",
        ];
        let short_endings = [
            "ai", "ơi", "oi", "ôi", "ui", "ưi", "ao", "eo", "êu", "iu", "an", "ơn", "in", "en", "ên", "on", "ôn", "un",
            "ưn", "am", "ơm", "im", "em", "êm", "om", "ôm", "um", "ưm", "aN", "ơN", "iN", "eN", "êN", "ưN", "at", "ơt",
            "it", "et", "êt", "ot", "ôt", "ut", "ưt", "ak", "ơk", "ik", "ek", "êk", "ok", "ôk", "uk", "ưk", "ap", "ơp",
            "ip", "ep", "êp", "op", "ôp", "up", "ưp", "ia", "ua", "ưa", "uôN", "yt", "yn", "ym", "yC", "yp", "yk", "yN",
        ];
        let medium_endings = [
            "ăt", "ât", "ăk", "âk", "ăp", "âp", "ăn", "ân", "ăN", "âN", "ăm", "âm", "aJ", "iJ", "êJ", "yJ", "ôN", "uN",
            "oN", "aC", "iC", "êC", "yC",
        ];
        Features {
            has_vvc: ends_with_any(loi, &vvc_endings),
            has_final_stop: ends_with_any(loi, &["k", "t", "C", "p"]),
            has_initial: initials.iter().any(|initial| loi.starts_with(initial)),
            vi_tri_ngan: ends_with_any(loi, &short_endings) || (loi.ends_with("uya") && lyric != "qua"),
            vi_tri_dai: ends_with_any(loi, &["ay", "ây", "uy", "au", "âu", "oa", "oe", "uê"]) || lyric.ends_with("qua"),
            vi_tri_tb: ends_with_any(loi, &medium_endings),
        }
    }

    /// `ViTri`, the position of the vowel-to-ending transition, before the per-shape adjustments.
    pub fn vowel_end_position(&self, symbols: &str, timing: &Timing) -> i32 {
        let mut position = timing.short;
        if self.vi_tri_tb {
            position = timing.medium;
        }
        if self.vi_tri_ngan {
            position = timing.short;
        }
        if self.vi_tri_dai {
            position = timing.long;
        }
        if symbols.ends_with("uôN") {
            position = timing.short;
        }
        position
    }
}

/// `V1 + V2` endings whose closing nasal is sung as "m".
pub(super) fn rounded_ng_tail(pair: &str, tail: String) -> String {
    if matches!(pair, "Ong" | "ung" | "ong") {
        "m".to_string()
    } else {
        tail
    }
}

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

    fn breath_number(&self) -> String {
        let number = self.sub_from(5);
        if number.is_empty() {
            "1".to_string()
        } else {
            number
        }
    }
}

/// The phonemes of a note that starts a phrase. `vi_tri` changes even when nothing is emitted, as the
/// C# shares one variable with the phrase-continuing pass that follows.
fn phrase_start(s: &Syllable, vi_tri: &mut i32, emit: bool, out: &mut Vec<Phoneme>) {
    let f = &s.features;
    let t = &s.timing;
    let len = s.len;
    let mut push = |phoneme: String, position: i32| {
        if emit {
            out.push(at(phoneme, position));
        }
    };

    if len == 1 {
        let n = vowels_and_initials(s.loi);
        push(format!("-{n}"), 0);
        if s.no_next {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 2 && f.has_initial {
        let n = vowels_and_initials(s.loi);
        let n2 = vowels(&s.sub(1, 1));
        push(n, 0);
        if s.no_next {
            push(format!("{n2}-"), t.end);
        }
    }
    if len == 2 && !f.has_initial {
        let mut v1 = s.sub(0, 1);
        if ends_with_any(s.loi, &["oa", "oe"]) {
            v1 = "u".to_string();
        }
        let v1 = vowels(&v1);
        let mut v2 = vowels_and_finals(&s.sub(1, 1));
        if ends_with_any(s.loi, &["ia", "ua", "ưa"]) {
            v2 = "A".to_string();
        }
        if s.lyric == "ao" || s.lyric == "eo" {
            v2 = "u".to_string();
        }
        let n = rounded_ng_tail(&format!("{v1}{v2}"), v2.clone());
        push(format!("-{v1}"), 0);
        push(format!("{v1}{v2}"), *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 3 && !f.has_vvc && !f.has_initial {
        let mut v1 = s.sub(0, 1);
        if s.loi.starts_with("oa") || s.loi.starts_with("oe") {
            v1 = "u".to_string();
        }
        let v1 = vowels(&v1);
        let v2 = vowels(&s.sub(1, 1));
        let v3 = vowels_and_finals(&s.sub(2, 1));
        let n = rounded_ng_tail(&format!("{v2}{v3}"), v3.clone());
        if f.vi_tri_dai {
            *vi_tri = t.medium;
        }
        push(format!("-{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(format!("{v2}{v3}"), *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 3 && f.has_vvc && !f.has_initial {
        let v1 = vowels(&s.sub(0, 1));
        let vvc = vowels_and_finals(s.loi);
        let c = finals(&s.sub_from(2));
        push(format!("-{v1}"), 0);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{c}-"), t.end);
        }
    }
    if len == 3 && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let mut v1 = s.sub(1, 1);
        if ends_with_any(s.loi, &["oa", "oe"]) {
            v1 = "u".to_string();
        }
        let v1 = vowels(&v1);
        let mut v2 = vowels_and_finals(&s.sub_from(2));
        if ends_with_any(s.loi, &["ia", "ua", "ưa"]) && s.lyric != "qua" {
            v2 = "A".to_string();
        }
        if s.lyric.ends_with("ao") || s.lyric.ends_with("eo") {
            v2 = "u".to_string();
        }
        let n = rounded_ng_tail(&format!("{v1}{v2}"), v2.clone());
        push(format!("{c}{v1}"), 0);
        push(format!("{v1}{v2}"), *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 4 && !f.has_initial && f.has_vvc {
        let v1 = vowels(&s.sub(0, 1));
        let v2 = vowels(&s.sub(1, 1));
        let vvc = vowels_and_finals(&s.sub_from(1));
        let c = finals(&s.sub_from(3));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("-{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{c}-"), t.end);
        }
    }
    if len == 4 && f.has_vvc && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let vvc = vowels_and_finals(&s.sub_from(1));
        let c2 = finals(&s.sub_from(3));
        push(format!("{c}{v1}"), 0);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{c2}-"), t.end);
        }
    }
    if len == 4 && f.has_initial && !f.has_vvc {
        let (c, mut v1, v2) = (s.sub(0, 1), s.sub(1, 1), s.sub(2, 1));
        if format!("{v1}{v2}") == "oa" || format!("{v1}{v2}") == "oe" {
            v1 = "u".to_string();
        }
        let c = initials(&c);
        let v1 = vowels(&v1);
        let v2 = vowels(&v2);
        let vc = vowels_and_finals(&s.sub_from(2));
        let n = vowels_and_finals(&s.sub_from(3));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{c}{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 5 && f.has_vvc && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let v2 = vowels(&s.sub(2, 1));
        let vvc = vowels_and_finals(&s.sub_from(2));
        let n = replace_seq(&s.sub_from(4), &NASAL_SYMBOLS);
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{c}{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if s.lyric.starts_with("breath") {
        push(format!("breath{}", s.breath_number()), 0);
    }
}

/// The phonemes of a note that follows `vow`, the previous note's tail sound.
fn phrase_continuation(s: &Syllable, vow: &str, pr: &str, vcp: i32, vi_tri: &mut i32, out: &mut Vec<Phoneme>) {
    let f = &s.features;
    let t = &s.timing;
    let len = s.len;
    let prev_open = !ends_with_any(pr, &["t", "C", "p", "k", "breaT"]);
    let prev_voiced = ends_with_any(pr, &["J", "n", "m", "N"]);
    let sep = if prev_voiced { " " } else { "" };
    let mut push = |phoneme: String, position: i32| out.push(at(phoneme, position));

    if len == 1 {
        let sep = if prev_voiced && s.lyric != "-" { " " } else { "" };
        if s.no_next {
            let n = vowels_and_initials(s.loi);
            push(format!("{vow}{sep}{n}"), 0);
            push(format!("{n}-"), t.end);
        } else {
            push(vowels_and_initials(&format!("{vow}{sep}{}", s.loi)), 0);
        }
    }
    if s.loi == "R" {
        push(format!("{vow} R"), 0);
    }
    if len == 2 && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v = vowels(&s.sub(1, 1));
        if prev_open {
            push(format!("{vow} {c}"), vcp);
        }
        push(format!("{c}{v}"), 0);
        if s.no_next {
            push(format!("{v}-"), t.end);
        }
    }
    if len == 2 && !f.has_initial {
        let mut v1 = vowels(&s.sub(0, 1));
        let mut v2 = vowels_and_finals(&s.sub(1, 1));
        if ends_with_any(s.loi, &["ia", "ua", "ưa"]) {
            v2 = "A".to_string();
        }
        if ends_with_any(s.loi, &["oa", "oe"]) {
            v1 = "u".to_string();
        }
        if s.lyric == "ao" || s.lyric == "eo" {
            v2 = "u".to_string();
        }
        let n = rounded_ng_tail(&format!("{v1}{v2}"), v2.clone());
        push(format!("{vow}{sep}{v1}"), 0);
        push(format!("{v1}{v2}"), *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 3 && !f.has_vvc && !f.has_initial {
        let mut v1 = s.sub(0, 1);
        if s.loi.starts_with("oa") || s.loi.starts_with("oe") {
            v1 = "u".to_string();
        }
        let v1 = vowels(&v1);
        let v2 = vowels(&s.sub(1, 1));
        let vc = vowels_and_finals(&s.sub_from(1));
        let n = vowels_and_finals(&s.sub_from(2));
        if f.vi_tri_dai {
            *vi_tri = t.medium;
        }
        push(format!("{vow}{sep}{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 3 && f.has_vvc && !f.has_initial {
        let v1 = vowels(&s.sub(0, 1));
        let vvc = vowels_and_finals(s.loi);
        let n = finals(&s.sub_from(2));
        push(format!("{vow}{sep}{v1}"), 0);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 3 && f.has_initial {
        let mut v1 = s.sub(1, 1);
        let mut v2 = s.sub_from(2);
        if ends_with_any(s.loi, &["ia", "ua", "ưa"]) && s.lyric != "qua" {
            v2 = "A".to_string();
        }
        if ends_with_any(s.loi, &["oa", "oe"]) {
            v1 = "u".to_string();
        }
        if s.lyric.ends_with("ao") || s.lyric.ends_with("eo") {
            v2 = "u".to_string();
        }
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&v1);
        let v2 = vowels_and_finals(&v2);
        let n = rounded_ng_tail(&format!("{v1}{v2}"), v2.clone());
        if prev_open {
            push(format!("{vow} {c}"), vcp);
        }
        push(format!("{c}{v1}"), 0);
        push(format!("{v1}{v2}"), *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 4 && !f.has_initial && f.has_vvc {
        let v1 = vowels(&s.sub(0, 1));
        let v2 = vowels(&s.sub(1, 1));
        let vvc = vowels_and_finals(&s.sub_from(1));
        let n = finals(&s.sub_from(3));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        push(format!("{vow}{sep}{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 4 && f.has_vvc && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let vvc = vowels_and_finals(&s.sub_from(1));
        let n = finals(&s.sub_from(3));
        if prev_open {
            push(format!("{vow} {c}"), vcp);
        }
        push(format!("{c}{v1}"), 0);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 4 && f.has_initial && !f.has_vvc {
        let (c, mut v1, v2) = (s.sub(0, 1), s.sub(1, 1), s.sub(2, 1));
        if format!("{v1}{v2}") == "oa" || format!("{v1}{v2}") == "oe" {
            v1 = "u".to_string();
        }
        let c = initials(&c);
        let v1 = vowels(&v1);
        let v2 = vowels(&v2);
        let vc = vowels_and_finals(&s.sub_from(2));
        let n = vowels_and_finals(&s.sub_from(3));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        if prev_open {
            push(format!("{vow} {c}"), vcp);
        }
        push(format!("{c}{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if len == 5 && f.has_vvc && f.has_initial {
        let c = initials(&s.sub(0, 1));
        let v1 = vowels(&s.sub(1, 1));
        let v2 = vowels(&s.sub(2, 1));
        let vvc = vowels_and_finals(&s.sub_from(2));
        let n = finals(&s.sub_from(4));
        *vi_tri = if f.vi_tri_ngan { t.short } else { t.medium };
        if prev_open {
            push(format!("{vow} {c}"), vcp);
        }
        push(format!("{c}{v1}"), 0);
        push(format!("{v1}{v2}"), t.long);
        push(vvc, *vi_tri);
        if s.ends_open() {
            push(format!("{n}-"), t.end);
        }
    }
    if s.lyric.starts_with("breath") {
        if vow != "-" {
            push(format!("{vow}-"), -60);
        }
        push(format!("breath{}", s.breath_number()), 0);
    }
}

/// The previous note's tail sound adjusted by its spelling: "A" after a diphthong ending in "a",
/// "m"/"ng" after rounded "ng", "u" after "ao"/"eo" and "-" after a breath.
pub(super) fn adjusted_previous_tail(mut vow: String, pr: &str) -> String {
    if ends_with_any(pr, &["ua", "ưa", "ia", "uya"]) {
        vow = "A".to_string();
    }
    if pr.ends_with("uôN") {
        vow = "ng".to_string();
    } else if ends_with_any(pr, &["uN", "ôN", "oN"]) {
        vow = "m".to_string();
    }
    if pr.ends_with("breaT") {
        vow = "-".to_string();
    }
    if pr.ends_with("ao") || pr.ends_with("eo") {
        vow = "u".to_string();
    }
    vow
}

#[derive(Default)]
pub struct VietnameseCvvcPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for VietnameseCvvcPhonemizer {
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
        let timing = Timing::new(total_duration, 7);
        let mut vi_tri = features.vowel_end_position(&current.symbols, &timing);
        let syllable = Syllable {
            lyric: &current.lyric,
            loi: &current.symbols,
            len: current.len(),
            features,
            timing,
            no_next: next_neighbour.is_none() && note.lyric != "R",
        };

        let mut phonemes = Vec::new();
        phrase_start(&syllable, &mut vi_tri, prev_neighbour.is_none(), &mut phonemes);
        if let Some(prev) = prev_neighbour {
            if let Some(vow) = previous_tail(prev, &VOWEL_LOOKUP) {
                let pr = previous_symbols(&prev.lyric, "Z");
                let vow = adjusted_previous_tail(vow, &pr);
                let vcp = vc_position(prev_neighbour, &current.symbols);
                phrase_continuation(&syllable, &vow, &pr, vcp, &mut vi_tri, &mut phonemes);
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

    #[test]
    fn leading_phoneme_uses_the_shifted_note_pitch_without_a_previous_note() {
        assert_eq!(leading_phoneme(&mut VietnameseCvvcPhonemizer::default(), false), "pitch-75");
    }

    #[test]
    fn leading_phoneme_uses_the_shifted_previous_note_pitch() {
        assert_eq!(leading_phoneme(&mut VietnameseCvvcPhonemizer::default(), true), "pitch-63");
    }

    #[test]
    fn ending_phoneme_uses_the_extender_pitch() {
        assert_eq!(ending_phoneme(&mut VietnameseCvvcPhonemizer::default()), "pitch-84");
    }

    fn aliases(lyrics: &[&str]) -> Vec<String> {
        let singer = crate::test_support::TestSinger::temp(&format!("vie_cvvc_{}", lyrics.join("_")), &[]);
        let groups = crate::test_support::single_phoneme_notes(lyrics, &vec!["C4"; lyrics.len()], &vec![""; lyrics.len()]);
        crate::test_support::run_groups_on(&mut VietnameseCvvcPhonemizer::default(), singer, &groups)
    }

    #[test]
    fn phrase_splits_cv_vowel_transition_and_vc() {
        assert_eq!(aliases(&["hoa", "bán"]), ["hu", "ua", "a b", "ba", "an", "n-"]);
    }

    #[test]
    fn diphthong_ending_in_a_continues_as_a_and_breath_closes() {
        assert_eq!(aliases(&["mưa", "breath"]), ["mU", "UA", "A-", "breath1"]);
    }
}
