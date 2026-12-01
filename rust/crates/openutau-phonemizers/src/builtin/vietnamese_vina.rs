//! `VietnameseVINAPhonemizer`: VINA-style aliases with glide onsets ("Kw"), "@0"/"u0"/"i0" tails and
//! "'" (fry) and "." (glottal) markers.
//!
//! Several C# branches add phonemes after an `if/else` without braces, so they run on both paths; the
//! port keeps those duplicated phonemes.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use super::vietnamese::{
    at, contains_any, ends_with_any, finals, initials, lookup_tail, map_to_pitched_aliases, note_symbols,
    previous_symbols, replace_seq, starts_with_any, vc_position, vowel_lookup, vowels, vowels_and_finals,
    vowels_and_initials, CurrentLyric, Timing, NASAL_SYMBOLS,
};
use crate::util::{substring, substring_from};

const VOWELS: [&str; 16] = [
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
    "-=c,C,t,T,-,p,P,R,',1,2,3,4,5",
    ".=.",
];

static VOWEL_LOOKUP: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| vowel_lookup(&VOWELS));

/// The vowel symbols without "y" to "i", followed by the final consonant symbols.
fn vowels_keep_y_and_finals(text: &str) -> String {
    let pairs = [("ă", "a"), ("â", "A"), ("ơ", "@"), ("ê", "E"), ("ô", "O"), ("ư", "U"), ("C", "ch"), ("N", "ng"), ("J", "nh")];
    replace_seq(text, &pairs)
}

fn is_rounded_ng(pair: &str) -> bool {
    matches!(pair, "Ong" | "ung" | "ong")
}

/// Spelling features of the current note. Field names follow the C# variables.
struct Syllable {
    lyric: String,
    loi: String,
    len: usize,
    no_next: bool,
    /// The lyric ends with "'".
    fry: bool,
    has_vvc: bool,
    has_final_stop: bool,
    has_initial: bool,
    /// `VV_`: ends in a vowel pair that closes into its second vowel.
    ends_in_vowel_pair: bool,
    /// `wV`: contains a w-glide such as "oa" or "uy".
    has_glide: bool,
    /// `_C`: a continuant onset that gets its own "- C" lead-in at a phrase start.
    has_lead_in_onset: bool,
    /// `_Cw`: an onset written with its glide ("Kw", "sw", "zw", "Ky").
    has_glide_onset: bool,
    /// `_CV`: an onset sung together with the vowel as "- CV".
    has_dash_onset: bool,
    /// `wAn`: "uân" after "kh" or "d/gi/r" is split into "Cw", "_w@" and "An".
    splits_uan: bool,
    /// `H`: an onset that needs no VC transition after a final stop.
    has_hard_onset: bool,
    timing: Timing,
    vi_tri: i32,
    vcp: i32,
}

impl Syllable {
    fn new(raw_lyric: &str, total_duration: i32, no_next: bool, prev_neighbour: Option<&Note>) -> Self {
        let current = CurrentLyric::new(raw_lyric, &note_symbols("C"));
        let len = current.len();
        let CurrentLyric { lyric, symbols: loi } = current;
        let vvc_parts = [
            "iên", "iêN", "iêm", "iêt", "iêk", "iêp", "iêu", "yên", "yêN", "yêm", "yêt", "yêk", "yêp", "yêu", "uôn",
            "uôN", "uôm", "uôt", "uôk", "uôi", "ươn", "ươN", "ươm", "ươt", "ươk", "ươp", "ươi", "ươu",
        ];
        let initials = [
            "b", "C", "d", "f", "g", "h", "k", "K", "l", "m", "n", "N", "J", "r", "s", "t", "T", "Z", "v", "w", "z", "p",
            "'", ".",
        ];
        let short_endings = [
            "ai", "ơi", "oi", "ôi", "ui", "ưi", "ao", "eo", "êu", "iu", "an", "ơn", "in", "en", "ên", "on", "ôn", "un",
            "ưn", "am", "ơm", "im", "em", "êm", "om", "ôm", "um", "ưm", "aN", "ơN", "iN", "eN", "êN", "ưN", "at", "ơt",
            "it", "et", "êt", "ot", "ôt", "ut", "ưt", "ak", "ơk", "ik", "ek", "êk", "ok", "ôk", "uk", "ưk", "ap", "ơp",
            "ip", "ep", "êp", "op", "ôp", "up", "ưp", "ia", "ua", "ưa", "uôN", "yt", "yn", "ym", "yC", "yp", "yk", "yN",
        ];
        let medium_parts = [
            "ăt", "ât", "ăk", "âk", "ăp", "âp", "ăn", "ân", "ăN", "âN", "ăm", "âm", "aJ", "iJ", "êJ", "yJ", "ôN", "uN",
            "oN", "aC", "iC", "êC", "yC",
        ];
        let medium_endings = ["oay", "uây", "ay", "ây", "oay'", "uây'", "ay'", "ây'"];
        let vowel_pairs = [
            "ai", "eo", "ua", "ưa", "ơi", "oi", "ôi", "ui", "ưi", "ya", "êu", "ưu", "ao", "ia", "ua", "ưa", "iu", "ai'",
            "eo'", "ua'", "ưa'", "ơi'", "oi'", "ôi'", "ui'", "ưi'", "ya'", "êu'", "ưu'", "ao'", "ia'", "ua'", "ưa'",
            "iu'",
        ];
        let glide_onsets = ["Ku", "Koa", "Koe", "Koă", "su", "soa", "soe", "soă", "zu", "zoa", "zoe", "zoă", "Ky", "Ki"];
        let hard_onsets = ["b", "d", "k", "l", "t", "T", "C", "m", "n", "J", "N", "h", "g", "."];

        let vi_tri_ngan = ends_with_any(&loi, &short_endings) || (loi.ends_with("uya") && lyric != "qua");
        let vi_tri_dai = ends_with_any(&loi, &["uy", "au", "âu", "oa", "oe", "uê"]) || lyric.ends_with("qua");
        let vi_tri_tb = contains_any(&loi, &medium_parts) || ends_with_any(&loi, &medium_endings);
        let timing = Timing::new(total_duration, 7);
        let mut vi_tri = timing.short;
        if vi_tri_tb {
            vi_tri = timing.medium;
        }
        if vi_tri_ngan {
            vi_tri = timing.short;
        }
        if vi_tri_dai {
            vi_tri = timing.long;
        }
        if loi.ends_with("uôN") {
            vi_tri = timing.short;
        }

        Syllable {
            no_next,
            fry: raw_lyric.ends_with('\''),
            has_vvc: contains_any(&loi, &vvc_parts),
            has_final_stop: ends_with_any(&loi, &["k", "t", "C", "p", "."]),
            has_initial: starts_with_any(&loi, &initials),
            ends_in_vowel_pair: ends_with_any(&loi, &vowel_pairs) && lyric != "qua",
            has_glide: contains_any(&loi, &["oa", "oe", "uâ", "uê", "uy", "uơ", "oă"]),
            has_lead_in_onset: starts_with_any(&loi, &["f", "K", "l", "m", "n", "J", "N", "s", "v", "z"]),
            has_glide_onset: starts_with_any(&loi, &glide_onsets),
            has_dash_onset: starts_with_any(&loi, &["g", "h", "'", "w", "y"]),
            splits_uan: starts_with_any(&loi, &["K", "z"]),
            has_hard_onset: starts_with_any(&loi, &hard_onsets),
            vcp: vc_position(prev_neighbour, &loi),
            timing,
            vi_tri,
            len,
            lyric,
            loi,
        }
    }

    fn sub(&self, start: usize, length: usize) -> String {
        substring(&self.loi, start, length)
    }

    fn sub_from(&self, start: usize) -> String {
        substring_from(&self.loi, start)
    }

    fn is_y_onset(&self) -> bool {
        self.lyric.starts_with('y') && !self.has_vvc
    }

    fn ends_with_a_diphthong(&self) -> bool {
        ends_with_any(&self.loi, &["ia", "ua", "ưa", "ya"]) && self.lyric != "qua"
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

/// "CV" + "N": the parts of a two-letter syllable with an onset.
struct OnsetVowel {
    lead_consonant: String,
    syllable: String,
    vowel: String,
}

fn onset_vowel(s: &Syllable) -> OnsetVowel {
    let second = s.sub(1, 1);
    let mut lead_consonant = vowels_and_initials(&s.sub(0, 1));
    if s.has_glide_onset {
        if second == "u" {
            lead_consonant.push('w');
        }
        if second == "i" || second == "y" {
            lead_consonant.push('y');
        }
    }
    OnsetVowel { lead_consonant, syllable: vowels_and_initials(&s.loi), vowel: vowels(&second) }
}

/// The parts of a three-letter syllable with an onset ("hoa", "hang", "hát").
struct Cvv {
    c: String,
    cw: String,
    v1: String,
    v1_1: String,
    v2: String,
    v2_2: String,
    n: String,
    is_kan: bool,
}

fn cvv(s: &Syllable) -> Cvv {
    let c = s.sub(0, 1);
    let mut v1 = s.sub(1, 1);
    let mut v2 = s.sub_from(2);
    let mut v2_2 = v2.clone();
    let mut cw = c.clone();
    let mut v1_1 = v1.clone();
    if s.loi.ends_with("uy") {
        v2 = "i".to_string();
        v2_2 = v2.clone();
    }
    let is_kan = s.loi.ends_with("cân") || s.loi.ends_with("kân");
    if v1 == "â" {
        v1 = "@".to_string();
    }
    if v1 == "ă" {
        v1_1 = "ae".to_string();
    }
    if s.has_glide && s.has_glide_onset {
        cw = format!("{c}w");
        v1 = "w".to_string();
    } else if s.has_glide {
        v1 = "w".to_string();
    } else if s.has_glide_onset {
        cw = format!("{c}w");
    }
    if v1 == "i" && s.has_glide_onset {
        cw = format!("{c}y");
    }
    let cw = initials(&cw);
    let c = initials(&c);
    let v1 = vowels(&v1);
    let mut v2 = vowels_and_finals(&v2);
    let mut v2_2 = vowels_keep_y_and_finals(&v2_2);
    let v1_1 = vowels_keep_y_and_finals(&v1_1);
    if s.ends_with_a_diphthong() {
        v2 = "@".to_string();
        v2_2 = "@".to_string();
    }
    let mut n = v2.clone();
    if is_rounded_ng(&format!("{v1}{v2}")) {
        n = "ng0".to_string();
    }
    if format!("{v1}{v2}") == "Ai" {
        v2 = "y".to_string();
        n = "i".to_string();
    }
    if s.loi.ends_with("ay") {
        v2 = "y".to_string();
        n = "i".to_string();
    }
    Cvv { c, cw, v1, v1_1, v2, v2_2, n, is_kan }
}

/// Emits a three-letter syllable with an onset. `lead` is the VC or "- C" lead-in, `kan_lead` the one
/// used for "cân"/"kân".
fn emit_cvv(s: &Syllable, p: &Cvv, lead: Option<String>, kan_lead: Option<String>, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let (c, v1, v1_1, v2, v2_2, n) = (&p.c, &p.v1, &p.v1_1, &p.v2, &p.v2_2, &p.n);
    if s.has_final_stop {
        out.extend(lead.map(|lead| at(lead, s.vcp)));
        out.push(at(format!("{c}{v1}"), 0));
        out.push(at(format!("{v1_1}{v2_2}"), s.vi_tri));
        return;
    }
    if p.is_kan {
        out.extend(kan_lead.map(|lead| at(lead, s.vcp)));
        out.push(at("kAn", 0));
        if s.no_next {
            out.push(at("n -", t.end));
        }
        return;
    }
    out.extend(lead.map(|lead| at(lead, s.vcp)));
    if s.ends_in_vowel_pair {
        out.push(at(format!("{c}{v1}"), 0));
        if s.no_next {
            out.push(at(format!("{v1_1}{v2} -"), t.end));
        } else {
            out.push(at(format!("{v1_1}{v2_2}"), s.vi_tri));
        }
    } else if s.has_glide {
        out.push(at(format!("{c}{v1}{v2_2}"), 0));
        if s.no_next {
            out.push(at(format!("{v2} -"), t.end));
        }
    } else {
        out.push(at(format!("{c}{v1}"), 0));
        out.push(at(format!("{v1_1}{v2_2}"), s.vi_tri));
        if s.no_next {
            out.push(at(format!("{n} -"), t.end));
        }
    }
}

/// The parts of a four-letter syllable with an onset and no "iê"/"uô"/"ươ" ("thoát", "toan", "toại").
/// The phrase-start pass leaves `v2_2` unconverted and keeps "y" to "i" in `vc`, unlike the other pass.
struct Cvvc {
    c: String,
    cw: String,
    v1: String,
    v2: String,
    v2_2: String,
    vc: String,
    n: String,
    n_: String,
}

fn cvvc(s: &Syllable, is_phrase_start: bool) -> Cvvc {
    let c = s.sub(0, 1);
    let mut cw = c.clone();
    let mut v1 = s.sub(1, 1);
    let mut v2 = s.sub(2, 1);
    let mut v2_2 = v2.clone();
    let vc = s.sub_from(2);
    let mut n = s.sub_from(3);
    let mut n_ = n.clone();
    if s.ends_with_a_diphthong() {
        n = "@".to_string();
        n_ = "@".to_string();
    }
    if v1 == "u" {
        v1 = "w".to_string();
    }
    if s.has_glide && s.has_glide_onset {
        cw = format!("{c}w");
        v1 = "w".to_string();
    } else if s.has_glide {
        v1 = "w".to_string();
    }
    if v1 == "i" {
        cw = format!("{c}y");
    }
    if v2 == "ă" {
        v2_2 = "ae".to_string();
    }
    if v2 == "â" {
        v2 = "@".to_string();
    }
    let (v2_2, vc) = if is_phrase_start {
        (v2_2, vowels_and_finals(&vc))
    } else {
        (vowels(&v2_2), vowels_keep_y_and_finals(&vc))
    };
    Cvvc {
        c: initials(&c),
        cw: initials(&cw),
        v1: vowels(&v1),
        v2: vowels(&v2),
        v2_2,
        vc,
        n: vowels_keep_y_and_finals(&n),
        n_: vowels_and_finals(&n_),
    }
}

/// The parts of a syllable with "iê"/"uô"/"ươ" after an onset: four letters ("tiên") or five ("thuyết").
struct CvVvc {
    c: String,
    cw: String,
    v1: String,
    v2: String,
    vvc: String,
    n: String,
}

fn cv_vvc(s: &Syllable) -> CvVvc {
    let c = s.sub(0, 1);
    let mut cw = c.clone();
    let mut v1 = s.sub(1, 1);
    let (v2, vvc, n) = if s.len == 4 {
        if v1 == "i" && s.has_glide_onset {
            cw = format!("{c}y");
        }
        (String::new(), s.sub_from(1), s.sub_from(3))
    } else {
        if s.has_glide && s.has_glide_onset {
            cw = format!("{c}w");
            v1 = "w".to_string();
        } else if s.has_glide {
            v1 = "w".to_string();
        }
        if v1 == "i" {
            cw = format!("{c}y");
        }
        (vowels(&s.sub(2, 1)), s.sub_from(2), s.sub_from(4))
    };
    CvVvc {
        c: initials(&c),
        cw: initials(&cw),
        v1: vowels(&v1),
        v2,
        vvc: vowels_and_finals(&vvc),
        n: replace_seq(&n, &NASAL_SYMBOLS),
    }
}

/// "uyết", "uyên": a glide, then "iê" and the final.
struct VVvc {
    v1: String,
    v2: String,
    vvc: String,
    c: String,
}

fn v_vvc(s: &Syllable) -> VVvc {
    let mut v1 = s.sub(0, 1);
    if v1 == "u" {
        v1 = "w".to_string();
    }
    VVvc { v1: vowels(&v1), v2: vowels(&s.sub(1, 1)), vvc: vowels_and_finals(&s.sub_from(1)), c: finals(&s.sub_from(3)) }
}

/// "ya", "yêu"-less syllables spelled with "y": `c` is "y", taken from the lyric itself.
struct YSyllable {
    c: String,
    v1: String,
    v2: String,
}

fn y_syllable(s: &Syllable) -> YSyllable {
    let c = substring(&s.lyric, 0, 1);
    let mut v1 = vowels_and_finals(&substring(&s.lyric, 1, 1));
    let mut v2 = vowels_and_finals(&substring(&s.lyric, 2, 1));
    if s.has_glide {
        v1 = "w".to_string();
    }
    if s.ends_with_a_diphthong() {
        v2 = "@".to_string();
    }
    if format!("{v1}{v2}") == "Ai" || s.loi.ends_with("ay") {
        v2 = "y".to_string();
    }
    YSyllable { c, v1, v2 }
}

/// Three-letter "y" syllable; `prefix` goes before the onset ("- " or nothing after a VC lead-in).
fn emit_y3(s: &Syllable, y: &YSyllable, prefix: &str, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let (c, v1, v2) = (&y.c, &y.v1, &y.v2);
    if s.has_final_stop {
        out.push(at(format!("{prefix}{c}{v1}"), 0));
        out.push(at(format!("{v1}{v2}"), s.vi_tri));
    } else if s.no_next {
        if s.ends_in_vowel_pair {
            out.push(at(format!("{prefix}{c}{v1}"), 0));
            out.push(at(format!("{v1}{v2} -"), t.end));
        } else if s.has_glide {
            out.push(at(format!("{prefix}{c}{v1}{v2}"), 0));
            out.push(at(format!("{v2} -"), t.end));
        } else {
            out.push(at(format!("{prefix}{c}{v1}"), 0));
            out.push(at(format!("{v1}{v2}"), s.vi_tri));
            out.push(at(format!("{v2} -"), t.end));
        }
    } else if s.has_glide {
        out.push(at(format!("{prefix}{c}{v1}{v2}"), 0));
    } else {
        out.push(at(format!("{prefix}{c}{v1}"), 0));
        out.push(at(format!("{v1}{v2}"), s.vi_tri));
    }
}

/// Two vowels or vowel + final without an onset ("oa", "ai", "an").
struct Vv {
    v1: String,
    v1_: String,
    v2: String,
    n: String,
}

fn vv(s: &Syllable) -> Vv {
    let mut v1 = s.sub(0, 1);
    let mut v1_ = v1.clone();
    let mut v2 = s.sub(1, 1);
    let mut n = v2.clone();
    if s.loi.starts_with("uy") {
        v2 = "i".to_string();
    }
    if matches!(format!("{v1}{v2}").as_str(), "ôN" | "uN" | "oN") {
        n = "ng0".to_string();
    }
    if v2 == "y" {
        n = "i".to_string();
    }
    if s.has_glide {
        v1 = "w".to_string();
    }
    if v1 == "â" {
        v1 = "@".to_string();
    }
    if matches!(format!("{v1}{v2}").as_str(), "ia" | "ua" | "ưa") {
        n = "@".to_string();
    }
    if v1 == "ă" {
        v1_ = "ae".to_string();
    }
    let mut v2 = vowels_keep_y_and_finals(&v2);
    if ends_with_any(&s.loi, &["ia", "ua", "ưa"]) {
        v2 = "@".to_string();
    }
    Vv { v1: vowels(&v1), v1_: vowels(&v1_), v2, n: vowels_keep_y_and_finals(&n) }
}

/// `split_glide`: a glide after an open previous note gets its own VC lead-in.
fn emit_vv(s: &Syllable, p: &Vv, prefix: &str, split_glide: bool, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let (v1, v1_, v2, n) = (&p.v1, &p.v1_, &p.v2, &p.n);
    if s.has_final_stop {
        out.push(at(format!("{prefix}{v1}"), 0));
        out.push(at(format!("{v1}{v2}"), s.vi_tri));
        return;
    }
    if s.has_glide {
        if split_glide {
            out.push(at(format!("{prefix}{v1}"), s.vcp));
            out.push(at(format!("{v1}{v2}"), 0));
        } else {
            out.push(at(format!("{prefix}{v1}{v2}"), 0));
        }
        if s.no_next {
            out.push(at(format!("{n} -"), t.end));
        }
    } else if s.ends_in_vowel_pair {
        out.push(at(format!("{prefix}{v1}"), 0));
        if s.no_next {
            out.push(at(format!("{v1}{n} -"), t.end));
        } else {
            out.push(at(format!("{v1}{n}"), s.vi_tri));
        }
    } else {
        out.push(at(format!("{prefix}{v1}"), 0));
        out.push(at(format!("{v1_}{v2}"), s.vi_tri));
        if s.no_next {
            out.push(at(format!("{n} -"), t.end));
        }
    }
}

/// Three vowels or two vowels + final without an onset ("oát", "oan", "oai").
struct Vvv {
    v1: String,
    v2: String,
    v2_2: String,
    v3: String,
    n: String,
}

fn vvv(s: &Syllable) -> Vvv {
    let mut v1 = s.sub(0, 1);
    let mut v2 = s.sub(1, 1);
    let mut v2_2 = v2.clone();
    let mut v3 = s.sub(2, 1);
    if s.ends_with_a_diphthong() {
        v3 = "@".to_string();
    }
    if s.has_glide {
        v1 = "w".to_string();
    }
    if v2 == "ă" {
        v2_2 = "ae".to_string();
    }
    if v2 == "â" {
        v2 = "@".to_string();
    }
    let v2 = vowels(&v2);
    let v3 = vowels_keep_y_and_finals(&v3);
    let mut n = v3.clone();
    if is_rounded_ng(&format!("{v2}{v3}")) {
        n = "ng0".to_string();
    }
    if v3 == "y" {
        n = "i".to_string();
    }
    Vvv { v1: vowels(&v1), v2, v2_2: vowels(&v2_2), v3, n }
}

/// "yên", "ướt": "iê"/"uô"/"ươ" with a final and no onset.
fn emit_vvc(s: &Syllable, prefix: &str, out: &mut Vec<Phoneme>) {
    let v1 = vowels(&s.sub(0, 1));
    let vvc = vowels_and_finals(&s.loi);
    let c = finals(&s.sub_from(2));
    out.push(at(format!("{prefix}{v1}"), 0));
    out.push(at(vvc, s.vi_tri));
    if s.no_next && !s.has_final_stop {
        out.push(at(format!("{c} -"), s.timing.end));
    }
}

fn phrase_start(s: &Syllable, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let len = s.len;
    if s.lyric == "qua" {
        if s.no_next {
            out.push(at("kwa", 0));
            out.push(at("a -", t.end));
        }
    } else {
        if len == 1 {
            let n = vowels_and_initials(&s.sub(0, 1));
            out.push(at(format!("- {n}"), 0));
            if s.no_next {
                out.push(at(format!("{n} -"), t.end));
            }
        }
        if len == 2 && s.has_initial {
            let p = onset_vowel(s);
            let syllable = if s.has_dash_onset { format!("- {}", p.syllable) } else { p.syllable };
            if s.has_lead_in_onset {
                out.push(at(format!("- {}", p.lead_consonant), s.vcp));
            }
            out.push(at(syllable, 0));
            if s.no_next {
                out.push(at(format!("{} -", p.vowel), t.end));
            }
        }
    }
    if !s.fry && len == 3 && s.has_initial {
        let mut p = cvv(s);
        if s.has_dash_onset {
            p.c = format!("- {}", p.c);
        }
        let lead = s.has_lead_in_onset.then(|| format!("- {}", p.cw));
        emit_cvv(s, &p, lead, None, out);
    }
    if !s.fry && len == 4 && !s.has_initial && s.has_vvc {
        let p = v_vvc(s);
        out.push(at(format!("- {}{}", p.v1, p.v2), 0));
        out.push(at(p.vvc, s.vi_tri));
        if s.no_next && !s.has_final_stop {
            out.push(at(format!("{} -", p.c), t.end));
        }
    }
    if !s.has_vvc && !s.fry && len == 4 && s.has_initial {
        cvvc_phrase_start(s, out);
    }
    if !s.fry && len == 4 && s.has_vvc && s.has_initial {
        let mut p = cv_vvc(s);
        if s.has_dash_onset {
            p.c = format!("- {}", p.c);
        }
        if s.has_lead_in_onset {
            out.push(at(format!("- {}", p.cw), s.vcp));
        }
        out.push(at(format!("{}{}", p.c, p.v1), 0));
        out.push(at(p.vvc, s.vi_tri));
        if !s.has_final_stop && s.no_next {
            out.push(at(format!("{} -", p.n), t.end));
        }
    }
    if !s.fry && len == 5 && s.has_vvc && s.has_initial {
        let mut p = cv_vvc(s);
        if s.has_dash_onset {
            p.c = format!("- {}", p.c);
        }
        let cvv = format!("{}{}{}", p.c, p.v1, p.v2);
        let lead = at(format!("- {}", p.cw), s.vcp);
        if s.has_final_stop || !s.no_next {
            if s.has_lead_in_onset {
                out.push(lead);
            }
            out.push(at(cvv, 0));
            out.push(at(p.vvc, s.vi_tri));
        } else {
            if s.has_lead_in_onset {
                out.push(lead);
                out.push(at(cvv, 0));
                out.push(at(p.vvc.clone(), s.vi_tri));
                out.push(at(format!("{} -", p.n), t.end));
            } else {
                out.push(at(cvv, 0));
            }
            out.push(at(p.vvc, s.vi_tri));
            out.push(at(format!("{} -", p.n), t.end));
        }
    }
    if s.lyric.starts_with("breath") {
        out.push(at(format!("breath{}", s.breath_number()), 0));
    }
    if s.is_y_onset() {
        if len == 2 {
            let c = substring(&s.lyric, 0, 1);
            let v = vowels_and_finals(&substring(&s.lyric, 1, 1));
            out.push(at(format!("- {c}{v}"), 0));
            if s.no_next {
                out.push(at(format!("{v} -"), s.vi_tri));
            }
        } else if len == 3 {
            emit_y3(s, &y_syllable(s), "- ", out);
        }
    } else {
        if !s.fry && len == 2 && !s.has_initial {
            emit_vv(s, &vv(s), "- ", false, out);
        }
        if !s.fry && len == 3 && !s.has_vvc && !s.has_initial {
            let p = vvv(s);
            let (v1, v2, v2_2, v3, n) = (&p.v1, &p.v2, &p.v2_2, &p.v3, &p.n);
            if s.has_final_stop && s.has_glide {
                out.push(at(format!("- {v1}{v2}"), 0));
                out.push(at(format!("{v2}{v3}"), s.vi_tri));
            } else if s.has_glide {
                out.push(at(format!("- {v1}{v2}"), 0));
                if s.no_next && s.ends_in_vowel_pair {
                    out.push(at(format!("{v2_2}{n} -"), t.end));
                } else {
                    out.push(at(format!("{v2_2}{v3}"), s.vi_tri));
                    if s.no_next {
                        out.push(at(format!("{n} -"), t.end));
                    }
                }
            }
        }
        if len == 3 && s.has_vvc && !s.has_initial {
            emit_vvc(s, "- ", out);
        }
    }
}

fn cvvc_phrase_start(s: &Syllable, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let p = cvvc(s, true);
    let c = if s.has_dash_onset { format!("- {}", p.c) } else { p.c.clone() };
    let (cw, v1, v2, v2_2, n, n_) = (&p.cw, &p.v1, &p.v2, &p.v2_2, &p.n, &p.n_);
    let lead = || at(format!("- {cw}"), s.vcp);
    let push_lead = |out: &mut Vec<Phoneme>| {
        if s.has_lead_in_onset {
            out.push(lead());
        }
    };

    if s.has_final_stop {
        push_lead(out);
        out.push(at(format!("{c}{v1}{v2}"), 0));
        out.push(at(p.vc.clone(), s.vi_tri));
    } else if s.lyric.ends_with("uân") || s.lyric.ends_with("uâng") {
        if !s.splits_uan {
            if s.loi.starts_with('.') {
                out.push(at(format!("{c}w@"), 0));
                out.push(at(format!("A{n}"), s.vi_tri));
            } else {
                push_lead(out);
                out.push(at(format!("{c}wA{n}"), 0));
            }
            if s.no_next {
                out.push(at(format!("{n_} -"), t.end));
            }
        } else if s.no_next {
            if s.has_lead_in_onset {
                out.push(lead());
                out.push(at(format!("{c}w"), 0));
                out.push(at("_w@", t.long));
                out.push(at(format!("A{n}"), t.medium));
                out.push(at(format!("{n_} -"), t.end));
            } else {
                out.push(at(format!("{c}w"), 0));
            }
            out.push(at("_w@", t.long));
            out.push(at(format!("A{n}"), t.medium));
            out.push(at(format!("{n_} -"), t.end));
        } else {
            push_lead(out);
            out.push(at(format!("{c}w"), 0));
            out.push(at("_w@", t.long));
            out.push(at(format!("A{n}"), t.medium));
        }
    } else {
        push_lead(out);
        out.push(at(format!("{c}{v1}{v2}"), 0));
        match (s.no_next, s.ends_in_vowel_pair) {
            (true, true) => out.push(at(format!("{v2}{n_} -"), t.end)),
            (true, false) => {
                out.push(at(format!("{v2_2}{n}"), s.vi_tri));
                out.push(at(format!("{n_} -"), t.end));
            }
            (false, true) => out.push(at(format!("{v2}{n}"), s.vi_tri)),
            (false, false) => out.push(at(format!("{v2_2}{n}"), s.vi_tri)),
        }
    }
}

/// The previous note's tail sound and spelling as VINA reads them.
struct PreviousNote {
    vow: String,
    has_final_stop: bool,
    /// `NoVCP`: no VC transition, after a stop before a hard onset or when the same sound continues.
    skips_vc: bool,
}

fn previous_note(s: &Syllable, prev: &Note) -> Option<PreviousNote> {
    let mut vow = lookup_tail(prev, &VOWEL_LOOKUP)?;
    let raw = prev.lyric.as_str();
    if raw.ends_with("nh") {
        vow = "nh".to_string();
    }
    if raw.ends_with("ng") {
        vow = "ng".to_string();
    }
    if ends_with_any(raw, &["ch", "t", "k", "p"]) {
        vow = "-".to_string();
    }
    let pr = previous_symbols(raw, "Z");
    let ends_with_a_diphthong = ends_with_any(&pr, &["ua", "ưa", "ia", "uya"]);
    if s.loi == "R" {
        if ends_with_a_diphthong {
            vow = "@".to_string();
        }
    } else {
        if ends_with_a_diphthong {
            vow = "@0".to_string();
        }
        if pr.ends_with("breaT") {
            vow = "-".to_string();
        }
        if ends_with_any(&pr, &["ao", "eo", "êu", "iu", "ưu"]) {
            vow = "u0".to_string();
        }
        if ends_with_any(&pr, &["ai", "ơi", "oi", "ôi", "ui", "ưi"]) {
            vow = "i0".to_string();
        }
    }
    if pr.ends_with("uôN") {
        vow = "ng".to_string();
    } else if ends_with_any(&pr, &["uN", "ôN", "oN"]) {
        vow = "ng0".to_string();
    }
    let has_final_stop = ends_with_any(&pr, &["t", "C", "p", "k", "'"]);
    if has_final_stop && s.has_lead_in_onset {
        for (ending, tail) in [("t", "t"), ("C", "ch"), ("p", "p"), ("k", "k"), ("'", "-")] {
            if pr.ends_with(ending) {
                vow = tail.to_string();
            }
        }
    }
    let last_letter = pr.chars().last().map(String::from).unwrap_or_default();
    let continues_same_sound = last_letter == s.sub(0, 1) && vow != "ng0";
    let skips_vc = (s.has_hard_onset && has_final_stop) || continues_same_sound;
    Some(PreviousNote { vow, has_final_stop, skips_vc })
}

/// `vow` keeps the C# string mutations ("vow + ' '", "." after a stop) from block to block.
fn phrase_continuation(s: &Syllable, prev: &PreviousNote, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let len = s.len;
    let prev_stop = prev.has_final_stop;
    let mut vow = prev.vow.clone();

    if s.lyric == "qua" {
        if !prev.skips_vc {
            out.push(at(format!("{vow} k"), s.vcp));
        }
        out.push(at("kwa", 0));
        if s.no_next {
            out.push(at("a -", t.end));
        }
        return;
    }
    if len == 1 && s.loi != "R" {
        let n = vowels_and_initials(&s.loi);
        let mut n2 = n.clone();
        if matches!(vow.as_str(), "o" | "O" | "u") && s.loi == "ng" {
            n2 = "ng0".to_string();
        }
        let is_nasal = matches!(s.loi.as_str(), "N" | "n" | "J" | "m");
        if !is_nasal {
            vow.push(' ');
        }
        if is_nasal && prev_stop {
            vow = "- ".to_string();
        } else if prev_stop {
            vow = ".".to_string();
        }
        out.push(at(format!("{vow}{n}"), 0));
        if s.no_next {
            out.push(at(format!("{n2} -"), t.end));
        }
    }
    if s.lyric == "R" {
        out.push(at(format!("{vow} --"), 0));
    }
    if len == 2 && s.has_initial {
        let p = onset_vowel(s);
        let syllable = if s.has_dash_onset && prev_stop { format!("- {}", p.syllable) } else { p.syllable };
        vow.push(' ');
        if !prev.skips_vc {
            out.push(at(format!("{vow}{}", p.lead_consonant), s.vcp));
        }
        out.push(at(syllable, 0));
        if s.no_next {
            out.push(at(format!("{} -", p.vowel), t.end));
        }
    }
    if !s.fry && len == 3 && s.has_initial {
        let mut p = cvv(s);
        if s.has_dash_onset && prev_stop {
            p.c = format!("- {}", p.c);
        }
        vow.push(' ');
        let lead = (!prev.skips_vc).then(|| format!("{vow}{}", p.cw));
        let kan_lead = (!prev.skips_vc).then(|| format!("{vow}k"));
        emit_cvv(s, &p, lead, kan_lead, out);
    }
    if !s.fry && len == 4 && !s.has_initial && s.has_vvc {
        let p = v_vvc(s);
        if prev_stop {
            vow = ".".to_string();
            out.push(at(format!("{vow}{}{}", p.v1, p.v2), 0));
        } else {
            vow.push(' ');
            out.push(at(format!("{vow}{}", p.v1), s.vcp));
            out.push(at(format!("{}{}", p.v1, p.v2), 0));
        }
        out.push(at(p.vvc, s.vi_tri));
        if s.no_next && !s.has_final_stop {
            out.push(at(format!("{} -", p.c), t.end));
        }
    }
    if !s.has_vvc && !s.fry && len == 4 && s.has_initial {
        vow.push(' ');
        cvvc_continuation(s, prev, &vow, out);
    }
    if !s.fry && len == 4 && s.has_vvc && s.has_initial {
        let mut p = cv_vvc(s);
        if s.has_dash_onset && prev_stop {
            p.c = format!("- {}", p.c);
        }
        vow.push(' ');
        if !prev.skips_vc {
            out.push(at(format!("{vow}{}", p.cw), s.vcp));
        }
        out.push(at(format!("{}{}", p.c, p.v1), 0));
        out.push(at(p.vvc, s.vi_tri));
        if !s.has_final_stop && s.no_next {
            out.push(at(format!("{} -", p.n), t.end));
        }
    }
    if !s.fry && len == 5 && s.has_vvc && s.has_initial {
        let mut p = cv_vvc(s);
        if s.has_dash_onset && prev_stop {
            p.n = format!("- {}", p.n);
        }
        vow.push(' ');
        if !prev.skips_vc {
            out.push(at(format!("{vow}{}", p.cw), s.vcp));
        }
        out.push(at(format!("{}{}{}", p.c, p.v1, p.v2), 0));
        out.push(at(p.vvc, s.vi_tri));
        if !s.has_final_stop && s.no_next {
            out.push(at(format!("{} -", p.n), t.end));
        }
    }
    if s.is_y_onset() {
        if len == 2 {
            let c = substring(&s.lyric, 0, 1);
            let v = vowels_and_finals(&substring(&s.lyric, 1, 1));
            vow.push(' ');
            if prev_stop {
                out.push(at(format!("- {c}{v}"), 0));
            } else {
                out.push(at(format!("{vow}{c}"), s.vcp));
                out.push(at(format!("{c}{v}"), 0));
            }
            if s.no_next {
                out.push(at(format!("{v} -"), t.end));
            }
        } else if len == 3 {
            let y = y_syllable(s);
            vow.push(' ');
            if prev_stop {
                emit_y3(s, &y, "- ", out);
            } else {
                out.push(at(format!("{vow}{}", y.c), s.vcp));
                emit_y3(s, &y, "", out);
            }
        }
    } else {
        if !s.fry && len == 2 && !s.has_initial {
            vow = if prev_stop { ".".to_string() } else { format!("{vow} ") };
            emit_vv(s, &vv(s), &vow, !prev_stop, out);
        }
        if !s.fry && len == 3 && !s.has_vvc && !s.has_initial {
            vow = if prev_stop { ".".to_string() } else { format!("{vow} ") };
            vvv_continuation(s, &vvv(s), &vow, prev_stop, out);
        }
        if len == 3 && s.has_vvc && !s.has_initial {
            vow = if prev_stop { ".".to_string() } else { format!("{vow} ") };
            emit_vvc(s, &vow, out);
        }
    }
    if s.lyric.starts_with("breath") {
        if vow != "-" {
            out.push(at(format!("{vow} -"), -60));
        }
        out.push(at(format!("breath{}", s.breath_number()), 0));
    }
}

fn vvv_continuation(s: &Syllable, p: &Vvv, vow: &str, prev_stop: bool, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let (v1, v2, v2_2, v3, n) = (&p.v1, &p.v2, &p.v2_2, &p.v3, &p.n);
    if prev_stop {
        out.push(at(format!("{vow}{v1}{v2}"), 0));
        if s.no_next && s.ends_in_vowel_pair {
            out.push(at(format!("{v2_2}{n} -"), t.end));
        } else {
            out.push(at(format!("{v2_2}{v3}"), s.vi_tri));
            if s.no_next {
                out.push(at(format!("{n} -"), t.end));
            }
        }
        return;
    }
    if !s.has_glide {
        return;
    }
    out.push(at(format!("{vow}{v1}"), s.vcp));
    out.push(at(format!("{v1}{v2}"), 0));
    if s.no_next && s.ends_in_vowel_pair {
        out.push(at(format!("{v2_2}{n} -"), t.end));
    } else {
        out.push(at(format!("{v2_2}{v3}"), s.vi_tri));
        if s.no_next {
            out.push(at(format!("{n} -"), t.end));
        }
    }
}

fn cvvc_continuation(s: &Syllable, prev: &PreviousNote, vow: &str, out: &mut Vec<Phoneme>) {
    let t = &s.timing;
    let mut p = cvvc(s, false);
    if s.has_dash_onset && prev.has_final_stop {
        p.n = format!("- {}", p.n);
    }
    let (c, cw, v1, v2, v2_2, n, n_) = (&p.c, &p.cw, &p.v1, &p.v2, &p.v2_2, &p.n, &p.n_);

    if prev.skips_vc {
        if s.has_final_stop {
            out.push(at(format!("{c}{v1}{v2}"), 0));
            out.push(at(p.vc.clone(), s.vi_tri));
        } else if s.lyric.ends_with("uân") {
            if !s.splits_uan {
                if s.loi.starts_with('.') {
                    out.push(at(format!("{c}w@"), 0));
                    out.push(at("An", s.vi_tri));
                    if s.no_next {
                        out.push(at("n -", t.end));
                    }
                } else {
                    out.push(at(format!("{c}wAn"), 0));
                }
                if s.no_next {
                    out.push(at("n -", t.end));
                }
            } else {
                out.push(at(format!("{c}w"), 0));
                out.push(at("w@", t.long));
                out.push(at("An", t.medium));
                if s.no_next {
                    out.push(at("n -", t.end));
                }
            }
        } else {
            out.push(at(format!("{c}{v1}{v2}"), 0));
            match (s.no_next, s.ends_in_vowel_pair) {
                (true, true) => out.push(at(format!("{v2}{n} -"), t.end)),
                (true, false) => {
                    out.push(at(format!("{v2_2}{n}"), s.vi_tri));
                    out.push(at(format!("{n} -"), t.end));
                }
                (false, true) => out.push(at(format!("{v2}{n}"), s.vi_tri)),
                (false, false) => out.push(at(format!("{v2_2}{n}"), s.vi_tri)),
            }
        }
        return;
    }

    out.push(at(format!("{vow}{cw}"), s.vcp));
    if s.has_final_stop {
        out.push(at(format!("{c}{v1}{v2}"), 0));
        out.push(at(p.vc.clone(), s.vi_tri));
    } else if s.lyric.ends_with("uân") || s.lyric.ends_with("uâng") {
        if !s.splits_uan {
            if s.loi.starts_with('.') {
                out.push(at(format!("{c}w@"), 0));
                out.push(at(format!("A{n}"), s.vi_tri));
            } else {
                out.push(at(format!("{c}wA{n}"), 0));
            }
            if s.no_next {
                out.push(at(format!("{n_} -"), t.end));
            }
        } else {
            out.push(at(format!("{c}w"), 0));
            out.push(at("_w@", t.long));
            out.push(at(format!("A{n}"), t.medium));
            if s.no_next {
                out.push(at(format!("{n_} -"), t.end));
            }
        }
    } else {
        out.push(at(format!("{c}{v1}{v2}"), 0));
        match (s.no_next, s.ends_in_vowel_pair) {
            (true, true) => out.push(at(format!("{v2}{n_} -"), t.end)),
            (true, false) => {
                out.push(at(format!("{v2_2}{n}"), s.vi_tri));
                out.push(at(format!("{n_} -"), t.end));
            }
            (false, true) => out.push(at(format!("{v2}{n}"), s.vi_tri)),
            (false, false) => out.push(at(format!("{v2_2}{n}"), s.vi_tri)),
        }
    }
}

#[derive(Default)]
pub struct VietnameseVinaPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for VietnameseVinaPhonemizer {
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
        let no_next = next_neighbour.is_none() && note.lyric != "R";
        let syllable = Syllable::new(&note.lyric, total_duration, no_next, prev_neighbour);

        let mut phonemes = Vec::new();
        // C# assigns a "?"-prefixed lyric to a phoneme variable it never returns.
        if !syllable.lyric.starts_with('?') {
            match prev_neighbour {
                None => phrase_start(&syllable, &mut phonemes),
                Some(prev) => {
                    if let Some(prev) = previous_note(&syllable, prev) {
                        phrase_continuation(&syllable, &prev, &mut phonemes);
                    }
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
        assert_eq!(leading_phoneme(&mut VietnameseVinaPhonemizer::default(), false), "pitch-75");
    }

    #[test]
    fn leading_phoneme_uses_the_shifted_previous_note_pitch() {
        assert_eq!(leading_phoneme(&mut VietnameseVinaPhonemizer::default(), true), "pitch-63");
    }

    #[test]
    fn ending_phoneme_uses_the_extender_pitch() {
        assert_eq!(ending_phoneme(&mut VietnameseVinaPhonemizer::default()), "pitch-84");
    }

    fn aliases(lyrics: &[&str]) -> Vec<String> {
        let singer = TestSinger::temp(&format!("vie_vina_{}", lyrics.join("_")), &[]);
        let groups = single_phoneme_notes(lyrics, &vec!["C4"; lyrics.len()], &vec![""; lyrics.len()]);
        run_groups_on(&mut VietnameseVinaPhonemizer::default(), singer, &groups)
    }

    #[test]
    fn continuant_onset_gets_a_lead_in_and_the_next_note_a_vc() {
        assert_eq!(aliases(&["la", "ba"]), ["- l", "la", "a b", "ba", "a -"]);
    }

    #[test]
    fn diphthong_tail_continues_as_at_zero() {
        assert_eq!(aliases(&["mưa", "a"]), ["- m", "mU", "U@", "@0 a", "a -"]);
    }
}
