//! `ArpasingPlusPhonemizer` (Cadlaxa): ARPAsing with fallbacks to whatever aliases a bank has, plus
//! automatic alternate selection; and `FilipinoPhonemizer`, which C# derives from it.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use openutau_core::api::{Note, PhonemeAttributes, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, UOto};
use regex::Regex;

use super::syllable_helpers::{contains_standalone_symbol, prefixes_longest_first, split_list};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::data;
use crate::g2p::{arpabet_plus_g2p, G2pRef};

const ARPASING_VOWELS: &str = "aa,ax,ae,ah,ao,aw,ay,eh,er,ey,ih,iy,ow,oy,uh,uw,a,e,i,o,u,ai,ei,oi,au,ou,ix,ux,\
aar,ar,axr,aer,ahr,aor,or,awr,aur,ayr,air,ehr,eyr,eir,ihr,iyr,ir,owr,our,oyr,oir,uhr,uwr,ur,\
aal,al,axl,ael,ahl,aol,ol,awl,aul,ayl,ail,ehl,el,eyl,eil,ihl,iyl,il,owl,oul,oyl,oil,uhl,uwl,ul,\
aan,an,axn,aen,ahn,aon,on,awn,aun,ayn,ain,ehn,en,eyn,ein,ihn,iyn,in,own,oun,oyn,oin,uhn,uwn,un,\
aang,ang,axng,aeng,ahng,aong,ong,awng,aung,ayng,aing,ehng,eng,eyng,eing,ihng,iyng,ing,owng,oung,oyng,oing,uhng,uwng,ung,\
aam,am,axm,aem,ahm,aom,om,awm,aum,aym,aim,ehm,em,eym,eim,ihm,iym,im,owm,oum,oym,oim,uhm,uwm,um,oh,\
eu,oe,yw,yx,wx,ox,ex,ea,ia,oa,ua,ean,eam,eang";

const MISSING_V_PHONEMES: [(&str, &str); 22] = [
    ("ax", "ah"), ("aa", "ah"), ("ae", "ah"), ("iy", "ih"), ("uh", "uw"), ("ix", "ih"), ("ux", "uh"), ("oh", "ao"),
    ("eu", "uh"), ("oe", "ax"), ("uy", "uw"), ("yw", "uw"), ("yx", "iy"), ("wx", "uw"), ("ea", "eh"), ("ia", "iy"),
    ("oa", "ao"), ("ua", "uw"), ("R", "-"), ("N", "n"), ("mm", "m"), ("ll", "l"),
];

const MISSING_C_PHONEMES: [(&str, &str); 10] = [
    ("nx", "n"), ("tx", "t"), ("dx", "d"), ("zh", "sh"), ("z", "s"), ("ng", "n"), ("cl", "q"), ("vf", "q"), ("dd", "d"),
    ("lx", "l"),
];

const ROMAJI_EXCEPTION: [&str; 5] = ["a", "e", "i", "o", "u"];

type FallbackTable = [(&'static str, &'static [&'static str])];

const VV_VOWEL1_FALLBACKS: &FallbackTable = &[
    ("aa", &["ah", "ay", "aw", "ae", "ao"]),
    ("ae", &["eh", "aw", "ay", "ah", "aa"]),
    ("ah", &["aa", "aw", "ay", "ae", "ao"]),
    ("ao", &["aa", "ow", "ah", "ay", "ae"]),
    ("ax", &["ah", "uh", "aa"]),
    ("eh", &["ey", "ax"]),
    ("er", &["r", "ah", "ax"]),
    ("ih", &["iy", "eh"]),
    ("iy", &["ih"]),
    ("uh", &["uw"]),
    ("uw", &["uh"]),
    ("aw", &["ae", "aa", "ah", "ay"]),
    ("ay", &["ah", "ae", "aw", "aa"]),
    ("ey", &["eh", "ae"]),
    ("oy", &["ow", "ao"]),
    ("ow", &["oy", "ao"]),
];

const VV_VOWEL2_FALLBACKS: &FallbackTable = &[
    ("aa", &["ah", "ay", "aw", "ae", "ao"]),
    ("ae", &["eh", "aw", "ay", "ah", "aa"]),
    ("ah", &["aa", "aw", "ay", "ae", "ao"]),
    ("ao", &["aa", "ow", "ah", "ay", "ae"]),
    ("ax", &["ah", "uh", "aa"]),
    ("eh", &["ey", "ax"]),
    ("er", &["r", "ah", "ax"]),
    ("ih", &["iy", "eh"]),
    ("uh", &["uw"]),
];

const CV_CONSONANT_FALLBACKS: &FallbackTable = &[
    ("b", &["p", "d", "v"]),
    ("ch", &["sh", "jh"]),
    ("d", &["p", "d", "v"]),
    ("dh", &["d", "v"]),
    ("dx", &["d"]),
    ("f", &["hh", "p", "th"]),
    ("g", &["k"]),
    ("hh", &["f"]),
    ("jh", &["ch"]),
    ("k", &["g"]),
    ("l", &["r"]),
    ("m", &["n"]),
    ("n", &["m"]),
    ("ng", &["n"]),
    ("p", &["b", "d"]),
    ("q", &["-"]),
    ("r", &["er", "w", "l"]),
    ("s", &["z", "f"]),
    ("sh", &["s", "zh"]),
    ("t", &["d", "k"]),
    ("th", &["s", "th"]),
    ("v", &["b", "f", "zh"]),
    ("w", &["uw", "uh"]),
    ("y", &["iy"]),
    ("z", &["s"]),
    ("zh", &["sh", "jh", "ch"]),
];

const CV_VOWEL_FALLBACKS: &FallbackTable = &[
    ("aa", &["ah", "ay", "aw", "ae", "ao"]),
    ("ae", &["eh", "aw", "ay", "ah", "aa"]),
    ("ah", &["aa", "aw", "ay", "ae", "ao"]),
    ("ao", &["aa", "ow", "ah", "ay", "ae"]),
    ("ax", &["ah", "uh", "aa"]),
    ("eh", &["ey", "ax"]),
    ("ih", &["iy", "eh"]),
    ("iy", &["ih"]),
    ("uh", &["uw"]),
    ("uw", &["uh"]),
    ("aw", &["ae", "aa", "ah", "ay"]),
    ("ay", &["ah", "ae", "aw", "aa"]),
    ("ey", &["eh", "ae"]),
    ("oy", &["ow", "ao"]),
    ("ow", &["oy", "ao"]),
];

const VC_VOWEL_FALLBACKS: &FallbackTable = &[
    ("aa", &["ah", "ae", "ao"]),
    ("ae", &["eh", "ah", "aa"]),
    ("ah", &["aa", "ae", "ao"]),
    ("ao", &["aa", "ow", "ah", "ae"]),
    ("ax", &["ah", "aa", "uh"]),
    ("eh", &["ah", "ey"]),
    ("er", &["r", "ah", "ax"]),
    ("ih", &["iy", "eh"]),
    ("iy", &["ih"]),
    ("uh", &["uw"]),
    ("uw", &["uh"]),
    ("aw", &["uw", "uh"]),
    ("ay", &["iy", "ih", "y"]),
    ("ey", &["iy", "ih", "y"]),
    ("oy", &["iy", "ih", "y"]),
    ("ow", &["uw", "uh"]),
];

const VC_CONSONANT_FALLBACKS: &FallbackTable = &[
    ("b", &["p", "d"]),
    ("ch", &["t", "k", "q", "p", "g"]),
    ("d", &["p", "b", "g"]),
    ("dh", &["d", "v"]),
    ("dx", &["d", "t", "r"]),
    ("f", &["s", "th"]),
    ("g", &["k", "p", "b"]),
    ("hh", &["f", "th"]),
    ("jh", &["d", "b", "g"]),
    ("k", &["t", "d", "g"]),
    ("l", &["r"]),
    ("m", &["n"]),
    ("n", &["m"]),
    ("ng", &["n", "m"]),
    ("p", &["b", "d", "g"]),
    ("q", &["t", "-"]),
    ("r", &["l", "w"]),
    ("s", &["z", "f"]),
    ("sh", &["s", "zh"]),
    ("t", &["d", "k"]),
    ("th", &["s", "th"]),
    ("v", &["f", "b", "zh"]),
    ("w", &["uw", "uh"]),
    ("y", &["iy"]),
    ("z", &["s"]),
    ("zh", &["sh", "jh", "ch"]),
];

const CC_CONSONANT1_FALLBACKS: &FallbackTable = &[
    ("b", &["p", "d"]),
    ("d", &["p", "b", "g"]),
    ("dh", &["d", "v"]),
    ("dx", &["d", "t", "r"]),
    ("f", &["s", "th"]),
    ("g", &["k", "p", "b"]),
    ("hh", &["f", "th"]),
    ("k", &["g", "d", "t"]),
    ("l", &["r"]),
    ("m", &["n"]),
    ("n", &["m"]),
    ("ng", &["n", "m"]),
    ("p", &["b", "d", "g"]),
    ("q", &["t", "-"]),
    ("r", &["w", "l"]),
    ("s", &["z", "f"]),
    ("sh", &["s", "zh"]),
    ("t", &["d", "k"]),
    ("th", &["s", "th"]),
    ("v", &["f", "b", "zh"]),
    ("w", &["uw", "uh"]),
    ("y", &["iy", "ih"]),
    ("z", &["s"]),
    ("zh", &["sh", "jh", "ch"]),
];

const CC_CONSONANT2_FALLBACKS: &FallbackTable = &[
    ("b", &["p", "d"]),
    ("ch", &["sh", "jh"]),
    ("d", &["p", "d", "v"]),
    ("dh", &["d", "v"]),
    ("dx", &["d"]),
    ("f", &["hh", "p", "th"]),
    ("g", &["k"]),
    ("hh", &["f"]),
    ("jh", &["ch"]),
    ("k", &["g"]),
    ("l", &["r"]),
    ("m", &["n"]),
    ("n", &["m"]),
    ("ng", &["n"]),
    ("p", &["b", "d"]),
    ("q", &["-"]),
    ("r", &["w", "l"]),
    ("s", &["z", "f"]),
    ("sh", &["s", "zh"]),
    ("t", &["d", "k"]),
    ("th", &["s", "th"]),
    ("v", &["b", "f", "zh"]),
    ("w", &["uw", "uh"]),
    ("y", &["iy"]),
    ("z", &["s"]),
    ("zh", &["jh", "ch"]),
];

fn fallbacks_of(table: &FallbackTable, key: &str) -> &'static [&'static str] {
    table.iter().find(|(k, _)| *k == key).map_or(&[], |(_, fallbacks)| fallbacks)
}

/// Affixes tried by `alias_format`; `None` for types the C# table does not know.
fn alias_formats(format_type: &str, prev_v: &str, t: &str) -> Option<Vec<String>> {
    let formats: Vec<String> = match format_type {
        "dynStart" | "dynMid" | "dynMid_vv" | "dynEnd" => vec![String::new()],
        "startingV" => vec!["-".into(), "- ".into(), "_".into(), "".into()],
        "vcEx" => vec![format!("{prev_v} "), prev_v.into()],
        "vvExtend" => vec!["".into(), "_".into(), "-".into(), "- ".into()],
        "cv" => vec!["-".into(), "".into(), "- ".into(), "_".into()],
        "cvStart" => vec!["-".into(), "- ".into(), "_".into()],
        "ending" => vec![format!(" {t}"), t.into()],
        "ending_mix" => vec![t.into(), format!(" {t}"), "--".into()],
        "cc" => vec!["".into(), "-".into(), "- ".into(), "_".into()],
        "cc_start" => vec!["- ".into(), "-".into(), "_".into()],
        "cc_end" => vec![format!(" {t}"), t.into(), "".into()],
        "cc_inB" => vec!["_".into(), "-".into(), "- ".into()],
        "cc_endB" => vec!["_".into(), t.into(), format!(" {t}")],
        "cc_mix" => vec![format!(" {t}"), " R".into(), t.into(), "".into(), "_".into(), format!("{t} "), t.into()],
        "cc1_mix" => vec!["".into(), " -".into(), "-".into(), " R".into(), "_".into(), "- ".into(), "-".into()],
        _ => return None,
    };
    Some(formats)
}

/// `(consonant, vowel)` halves of a dynamic alias: the parts around its first space, or the whole alias.
fn dynamic_parts(alias: &str) -> (&str, &str) {
    let mut parts = alias.split(' ');
    let first = parts.next().unwrap_or("");
    (first, parts.next().unwrap_or(""))
}

/// `Path.GetFileNameWithoutExtension(file).ToLower()` without dashes, spaces as underscores, runs collapsed.
fn normalize_wav_name(file: &str) -> String {
    let stem = Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    collapse_underscores(stem.to_lowercase().replace('-', "").trim().replace(' ', "_"))
}

fn collapse_underscores(mut text: String) -> String {
    while text.contains("__") {
        text = text.replace("__", "_");
    }
    text
}

fn format_for_chunking(clean_alias: &str) -> String {
    if clean_alias.is_empty() {
        return String::new();
    }
    collapse_underscores(clean_alias.to_lowercase().replace('-', "").trim().replace(' ', "_"))
}

fn merge_chunks(left: &str, right: &str) -> String {
    if left.is_empty() {
        return right.to_string();
    }
    if right.is_empty() {
        return left.to_string();
    }
    let right_parts: Vec<&str> = right.split('_').collect();
    if left.split('_').next_back() == right_parts.first().copied() {
        return format!("{left}_{}", right_parts[1..].join("_"));
    }
    format!("{left}_{right}")
}

#[derive(Clone)]
struct AltCandidate {
    alt: i32,
    oto: Option<Arc<UOto>>,
    padded_wav: String,
    is_phonetic: bool,
}

impl AltCandidate {
    fn from_oto(alt: i32, oto: Arc<UOto>) -> Self {
        let norm = normalize_wav_name(&oto.file);
        AltCandidate { alt, padded_wav: format!("_{norm}_"), is_phonetic: norm.chars().any(char::is_alphabetic), oto: Some(oto) }
    }

    fn file(&self) -> &str {
        self.oto.as_ref().map_or("", |o| o.file.as_str())
    }
}

fn score_transition(curr: &AltCandidate, prev: Option<&AltCandidate>, curr_chunk: &str, prev_chunk: &str) -> i64 {
    let mut score = 0;
    let padded = |chunk: &str| format!("_{chunk}_");
    if !curr.padded_wav.is_empty() && !curr_chunk.is_empty() && curr.padded_wav.contains(&padded(curr_chunk)) {
        score += 30;
    }
    if let Some(prev) = prev {
        if !prev.file().is_empty() && !curr.file().is_empty() && curr.file().to_uppercase() == prev.file().to_uppercase() {
            score += if curr.is_phonetic { 150 } else { 250 };
        }
    }
    if !prev_chunk.is_empty() && !curr_chunk.is_empty() {
        let overlap = padded(&merge_chunks(prev_chunk, curr_chunk));
        if curr.padded_wav.contains(&overlap) {
            score += 180;
        }
        if prev.is_some_and(|p| p.padded_wav.contains(&overlap)) {
            score += 180;
        }
    }
    if !prev_chunk.is_empty() && curr.padded_wav.contains(&padded(prev_chunk)) {
        score += 40;
    }
    if !curr_chunk.is_empty() && prev.is_some_and(|p| p.padded_wav.contains(&padded(curr_chunk))) {
        score += 40;
    }
    score
}

/// The part notes the automatic alternates look at; the notes given to `set_up`.
#[derive(Clone, Debug)]
struct PartNote {
    lyric: String,
    tone: i32,
    position: i32,
    duration: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Flavor {
    Arpasing,
    Filipino,
}

pub struct ArpasingPlus {
    state: SyllableBasedState,
    flavor: Flavor,
    phonetic_hint: bool,
    unotes: Vec<PartNote>,
    next_note_symbols: Option<Vec<String>>,
    running_oto: RefCell<Option<Arc<UOto>>>,
}

impl ArpasingPlus {
    fn new(flavor: Flavor) -> Self {
        let mut state = SyllableBasedState::default();
        let tails: &[(&str, &str)] = match flavor {
            Flavor::Arpasing => {
                state.vowels = split_list(ARPASING_VOWELS, ',');
                state.consonants = split_list("b,ch,d,dh,dr,dx,f,g,hh,jh,k,l,m,n,ng,p,q,r,s,sh,t,th,tr,v,w,y,z", ',');
                &[("ay", "y"), ("ey", "y"), ("oy", "y"), ("aw", "w"), ("ow", "w"), ("er", "r"), ("iy", "y")]
            }
            Flavor::Filipino => {
                state.vowels = split_list("a,e,i,o,u,ay,ey,oy,uy,aw,ew,ow,iw", ',');
                state.consonants = Vec::new();
                &[("ay", "y"), ("ey", "y"), ("oy", "y"), ("uy", "y"), ("aw", "w"), ("ew", "w"), ("ow", "w"), ("iw", "w")]
            }
        };
        state.diphthong_tails = tails.iter().map(|(d, t)| (d.to_string(), t.to_string())).collect();
        ArpasingPlus {
            state,
            flavor,
            phonetic_hint: false,
            unotes: Vec::new(),
            next_note_symbols: None,
            running_oto: RefCell::new(None),
        }
    }

    fn va(&self, alias: &str, tone: i32) -> String {
        self.validate_alias(alias, tone)
    }

    /// `HasOto(alias, tone) || HasOto(ValidateAlias(alias, tone), tone)`.
    fn has(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.va(alias, tone), tone)
    }

    /// The same check with `ValidateAlias(alias)`, which C# validates at tone 0.
    fn has_validated_at_zero(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.va(alias, 0), tone)
    }

    fn add_with_validated(&self, phonemes: &mut Vec<Option<String>>, tone: i32, alias: String) -> bool {
        let validated = self.va(&alias, tone);
        self.try_add_phoneme(phonemes, tone, &[alias, validated])
    }

    fn is_glide_consonant(&self, consonant: &str) -> bool {
        let base = self.base();
        let validated = self.va(consonant, 0);
        [consonant, validated.as_str()]
            .iter()
            .any(|c| base.liquid.iter().any(|l| l == c) || base.semivowel.iter().any(|s| s == c))
    }

    fn existing_or_validated(&self, candidate: &str, tone: i32) -> Option<String> {
        if self.has_oto(candidate, tone) {
            return Some(candidate.to_string());
        }
        let validated = self.va(candidate, tone);
        self.has_oto(&validated, tone).then_some(validated)
    }

    fn alias_format(&self, alias: &str, format_type: &str, tone: i32, prev_v: &str, t: &str) -> String {
        let Some(formats) = alias_formats(format_type, prev_v, t) else {
            return alias.to_string();
        };
        let dynamic_variations: Vec<String> = if format_type.contains("dynStart") {
            let (c, v) = dynamic_parts(alias);
            vec![format!("- {c}{v}"), format!("- {c} {v}"), format!("-{c} {v}"), format!("-{c}{v}"), format!("-{c}_{v}"), format!("- {c}_{v}")]
        } else if format_type.contains("dynMid") {
            let (c, v) = dynamic_parts(alias);
            vec![format!("{c}{v}"), format!("{c} {v}"), format!("{c}_{v}")]
        } else if format_type.contains("dynEnd") {
            let (v, c) = match alias.split_once(' ') {
                Some(_) => dynamic_parts(alias),
                None => ("", alias),
            };
            vec![format!("{v}{c} -"), format!("{v} {c}-"), format!("{v}{c}-"), format!("{v} {c} -")]
        } else {
            Vec::new()
        };
        if let Some(found) = dynamic_variations.iter().find_map(|variation| self.existing_or_validated(variation, tone)) {
            return found;
        }

        let is_mix = format_type.contains("mix");
        let is_ending = format_type.contains("end") || format_type.contains("End") && !format_type.contains("dynEnd");
        for (counter, format) in formats.iter().enumerate() {
            let candidate = if is_mix && counter < 4 {
                if counter % 2 == 0 {
                    format!("{alias}{format}")
                } else {
                    format!("{format}{alias}")
                }
            } else if is_ending {
                format!("{alias}{format}")
            } else {
                format!("{format}{alias}")
            };
            if let Some(found) = self.existing_or_validated(&candidate, tone) {
                return found;
            }
        }
        alias.to_string()
    }

    fn af(&self, alias: &str, format_type: &str, tone: i32) -> String {
        self.alias_format(alias, format_type, tone, "", "-")
    }

    /// Adds `[- C]` for the longest prefix of `consonant` that has a start alias, like `shr`, `sh`, `s`.
    fn add_start_consonant(&self, phonemes: &mut Vec<Option<String>>, consonant: &str, tone: i32, vowel_tone: i32) {
        for c in prefixes_longest_first(consonant) {
            let target = self.af(c, "cc_start", vowel_tone);
            let validated = self.va(&target, vowel_tone);
            if self.has_oto(&target, vowel_tone) || self.has_oto(&validated, vowel_tone) {
                self.try_add_phoneme(phonemes, tone, &[target, validated]);
                return;
            }
        }
        let target = self.af(consonant, "cc_start", vowel_tone);
        let validated = self.va(&target, vowel_tone);
        self.try_add_phoneme(phonemes, tone, &[target, validated]);
    }

    /// The C# "CC FALLBACKS": with no `[C1 C2]`, falls back on stop and tap exceptions.
    fn apply_cc_fallbacks(&self, phonemes: &mut Vec<Option<String>>, cc1: &mut String, c1: &str, c2: &str, tone: i32, vt: i32) {
        let missing = !self.has_oto(cc1, tone) || (!self.has_oto(&self.va(cc1, tone), tone) && !self.has_oto(&format!("{c1} {c2}"), tone));
        if !missing {
            return;
        }
        let exceptions = &self.state.cons_exceptions;
        match (exceptions.iter().any(|c| c == c1), exceptions.iter().any(|c| c == c2)) {
            (false, false) => {
                let end = self.va(&self.af(c1, "cc_endB", vt), vt);
                self.try_add_phoneme(phonemes, tone, &[end]);
            }
            (true, false) => *cc1 = self.af(c2, "cc_inB", vt),
            (false, true) => *cc1 = self.af(c1, "cc_endB", vt),
            (true, true) => cc1.clear(),
        }
    }

    fn get_pure_alias(&self, raw_alias: &str, singer: &SingerRef) -> String {
        if raw_alias.trim().is_empty() {
            return raw_alias.to_string();
        }
        let mut clean = raw_alias.to_string();
        let subbanks = singer.subbanks();
        let by_length_desc = |affixes: Vec<String>| {
            let mut seen = HashSet::new();
            let mut distinct: Vec<String> = affixes.into_iter().filter(|a| !a.is_empty() && seen.insert(a.clone())).collect();
            distinct.sort_by_key(|a| Reverse(a.chars().count()));
            distinct
        };
        if let Some(suffix) = by_length_desc(subbanks.iter().map(|s| s.suffix.clone()).collect()).into_iter().find(|s| clean.ends_with(s.as_str())) {
            clean.truncate(clean.len() - suffix.len());
        }
        if let Some(prefix) = by_length_desc(subbanks.iter().map(|s| s.prefix.clone()).collect()).into_iter().find(|p| clean.starts_with(p.as_str())) {
            clean = clean[prefix.len()..].to_string();
        }
        static TRAILING_NUMBER: once_cell::sync::Lazy<Regex> =
            once_cell::sync::Lazy::new(|| Regex::new(r"\s*\d+$").expect("valid pattern"));
        TRAILING_NUMBER.replace(&clean, "").trim().to_string()
    }

    fn mapped_oto(singer: &SingerRef, base_alias: &str, alt: i32, tone: i32, color: &str) -> Option<Arc<UOto>> {
        let format = if alt == 0 { base_alias.to_string() } else { format!("{base_alias}{alt}") };
        singer.try_get_mapped_oto(&format, tone, Some(color))
    }

    fn candidates(clean_alias: &str, singer: &SingerRef, tone: i32, color: &str) -> Vec<AltCandidate> {
        let base_alias = clean_alias.to_lowercase();
        let mut list: Vec<AltCandidate> = (0..25)
            .filter_map(|alt| Self::mapped_oto(singer, &base_alias, alt, tone, color).map(|oto| (alt, oto)))
            .filter(|(_, oto)| !oto.file.is_empty())
            .map(|(alt, oto)| AltCandidate::from_oto(alt, oto))
            .collect();
        if list.is_empty() {
            let oto = Self::mapped_oto(singer, &base_alias, 0, tone, color);
            list.push(AltCandidate { alt: 0, oto, padded_wav: String::new(), is_phonetic: false });
        }
        list
    }

    /// The part note under `position` and the one after it.
    fn unote_at(&self, position: i32) -> Option<usize> {
        if self.unotes.is_empty() {
            return None;
        }
        Some(self.unotes.iter().rposition(|n| n.position <= position).unwrap_or(0))
    }

    fn get_symbols_with_arpasing_hooks(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = default_get_symbols(self, note);
        self.phonetic_hint = note.phonetic_hint.as_deref().is_some_and(|h| !h.is_empty());
        let mut processed = Vec::new();
        for symbol in original? {
            // C# probes `"{str} {vowels}"`, which formats the vowel array's type name and never exists.
            let splits = (symbol == "dr" || symbol == "tr") && !self.has_oto(&format!("ay {symbol}"), note.tone);
            if splits {
                processed.extend(symbol.chars().map(String::from));
            } else {
                processed.push(symbol);
            }
        }
        Some(processed)
    }

    fn filipino_fallback_split(&self, lyric: &str) -> Vec<String> {
        let mut lyric = lyric.to_lowercase();
        let has_leading_apostrophe = lyric.starts_with('\'');
        let has_trailing_apostrophe = lyric.ends_with('\'');
        if has_leading_apostrophe {
            lyric.remove(0);
        }
        if has_trailing_apostrophe && !lyric.is_empty() {
            lyric.pop();
        }
        let by_length_desc = |symbols: &[String]| {
            let mut sorted = symbols.to_vec();
            sorted.sort_by_key(|s| Reverse(s.chars().count()));
            sorted
        };
        let consonants = by_length_desc(&self.state.consonants);
        let vowels = by_length_desc(&self.state.vowels);

        let mut split = Vec::new();
        let mut rest = lyric.as_str();
        while let Some(first) = rest.chars().next() {
            let matched = consonants.iter().chain(&vowels).find(|s| rest.starts_with(s.as_str()));
            let token = matched.cloned().unwrap_or_else(|| first.to_string());
            rest = &rest[token.len().max(first.len_utf8())..];
            split.push(token);
        }
        if has_leading_apostrophe {
            split.insert(0, "q".to_string());
        }
        if has_trailing_apostrophe {
            split.push("q".to_string());
        }
        split
    }

    fn apply_contextual_fallbacks(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> String {
        let has_space = alias.contains(' ');
        let vowels = &self.state.vowels;
        let consonants = &self.state.consonants;
        let is_symbol = |s: &str| vowels.iter().any(|v| v == s) || consonants.iter().any(|c| c == s) || s == "-" || s == "R";
        let parts: Option<(String, String)> = if has_space {
            let parts: Vec<&str> = alias.split(' ').collect();
            (parts.len() == 2).then(|| (parts[0].to_string(), parts[1].to_string()))
        } else {
            let mut all: Vec<&str> = vowels.iter().chain(consonants).map(String::as_str).chain(["-", "R"]).collect();
            all.sort_by_key(|p| Reverse(p.chars().count()));
            all.into_iter().find_map(|first| {
                let remainder = alias.strip_prefix(first)?;
                is_symbol(remainder).then(|| (first.to_string(), remainder.to_string()))
            })
        };
        let Some((p1, p2)) = parts else {
            return alias.to_string();
        };
        if suppressed.contains(&p1) && suppressed.contains(&p2) {
            return alias.to_string();
        }

        let phoneme_type = |ph: &str| {
            if self.state.tails.iter().any(|t| t == ph) {
                0
            } else if vowels.iter().any(|v| v == ph) {
                1
            } else if consonants.iter().any(|c| c == ph) {
                2
            } else {
                -1
            }
        };
        let empty: &FallbackTable = &[];
        let (dict1, dict2) = match (phoneme_type(&p1), phoneme_type(&p2)) {
            (2, 1) => (CV_CONSONANT_FALLBACKS, CV_VOWEL_FALLBACKS),
            (1, 2) => (VC_VOWEL_FALLBACKS, VC_CONSONANT_FALLBACKS),
            (2, 2) => (CC_CONSONANT1_FALLBACKS, CC_CONSONANT2_FALLBACKS),
            (1, 1) => (VV_VOWEL2_FALLBACKS, VV_VOWEL1_FALLBACKS),
            (0, 1) => (empty, CV_VOWEL_FALLBACKS),
            (1, 0) => (VC_VOWEL_FALLBACKS, empty),
            (0, 2) => (empty, CV_CONSONANT_FALLBACKS),
            (2, 0) => (VC_CONSONANT_FALLBACKS, empty),
            _ => (empty, empty),
        };
        let join = |a: &str, b: &str| if has_space { format!("{a} {b}") } else { format!("{a}{b}") };
        let options1 = fallbacks_of(dict1, &p1);
        let options2 = fallbacks_of(dict2, &p2);
        let candidates = options1
            .iter()
            .map(|o1| join(o1, &p2))
            .chain(options2.iter().map(|o2| join(&p1, o2)))
            .chain(options1.iter().flat_map(|o1| options2.iter().map(move |o2| join(o1, o2))));
        candidates.into_iter().find(|c| self.has_oto(c, tone)).unwrap_or_else(|| alias.to_string())
    }

    fn process_vcv(
        &mut self,
        syllable: &Syllable,
        prev_v: &str,
        cc: &[String],
        v: &str,
        current_word_cc: &[String],
        phonemes: &mut Vec<Option<String>>,
        last_c: &mut usize,
        first_c: &mut usize,
    ) -> String {
        let (tone, vt) = (syllable.tone, syllable.vowel_tone);
        let joined = cc.concat();
        let last = &cc[cc.len() - 1];
        let vcv = format!("{prev_v} {}{v}", cc[0]);
        let vcv2 = format!("{prev_v}{}{v}", cc[0]);
        let vcv_end = format!("{prev_v}{} {v}", cc[0]);
        let vccv = format!("{prev_v} {joined}{v}");
        let vccv3 = format!("{prev_v}{joined}");
        let both = |this: &Self, alias: &str| this.has_oto(alias, vt) && this.has_oto(&this.va(alias, 0), vt);
        let same_subbank = self.are_tones_from_the_same_subbank(tone, vt);
        let one = syllable.is_vcv_with_one_consonant();
        let more = syllable.is_vcv_with_more_than_one_consonant();
        let prev_word_count = syllable.prev_word_consonants_count;

        if same_subbank && one && both(self, &vcv) && prev_word_count == 0 && current_word_cc.len() == 1 {
            return vcv;
        }
        if same_subbank && one && both(self, &vcv2) && prev_word_count == 0 && current_word_cc.len() == 1 {
            return vcv2;
        }
        if same_subbank && one && prev_word_count == 1 && current_word_cc.is_empty() && both(self, &vcv_end) {
            return vcv_end;
        }
        if same_subbank && one && !self.has_oto(&vcv_end, vt) && !self.has_oto(&self.va(&vcv_end, 0), vt) && both(self, &vcv) {
            return vcv;
        }
        if same_subbank && more && both(self, &vccv) && prev_word_count == 0 {
            *last_c = 0;
            return vccv;
        }
        if same_subbank && more && both(self, &vccv3) {
            *last_c = 0;
            return self.af(&format!("{prev_v} {joined}{v}"), "dynMid", vt);
        }

        let mut base_phoneme = self.af(&format!("{last} {v}"), "dynMid", vt);
        let ccv = format!("{joined} {v}");
        let ccv1 = format!("{joined}{v}");
        // The C# loop over the cluster tests the same whole-cluster aliases on every pass.
        if current_word_cc.len() >= 2
            && !self.phonetic_hint
            && (self.has_validated_at_zero(&ccv, vt) || self.has_validated_at_zero(&ccv1, vt))
        {
            base_phoneme = self.af(&ccv, "dynMid", vt);
            *last_c = *first_c;
        }

        // The C# loop over `i` repeats the same checks, so the first pass decides.
        let vcc = format!("{prev_v} {}", cc.iter().take(2).map(String::as_str).collect::<String>());
        let vc = format!("{prev_v} {}", cc[0]);
        let has_ccv = !self.phonetic_hint
            && current_word_cc.len() >= 2
            && self.has_oto(&self.af(&format!("{joined} {v}"), "dynMid", vt), vt);
        let has_vc = self.has(&vc, tone);
        if !has_vc {
            if let Some(vc_try) = prefixes_longest_first(&cc[0]).map(|c| format!("{prev_v} {c}")).find(|a| self.has(a, tone)) {
                self.add_with_validated(phonemes, tone, vc_try);
                return base_phoneme;
            }
        }
        if self.has(&vcc, tone) && has_ccv {
            self.add_with_validated(phonemes, tone, vcc);
            *first_c = 1;
        } else if has_vc {
            self.add_with_validated(phonemes, tone, vc);
        }
        base_phoneme
    }

    fn process_cc(
        &mut self,
        syllable: &Syllable,
        cc: &[String],
        v: &str,
        current_word_cc: &[String],
        previous_word_cc: &[String],
        phonemes: &mut Vec<Option<String>>,
        base_phoneme: &mut Option<String>,
        mut last_c: usize,
        first_c: usize,
    ) {
        let (tone, vt) = (syllable.tone, syllable.vowel_tone);
        let last = &cc[cc.len().saturating_sub(1)];
        let lcv = format!("{last} {v}");
        let cv = format!("{last}{v}");
        let mut i = first_c;
        while i < last_c {
            let rest = cc[i + 1..].concat();
            let ccv = format!("{rest} {v}");
            let ccv1 = format!("{rest}{v}");
            let (c1, c2) = (cc[i].as_str(), cc[i + 1].as_str());
            let mut cc1 = cc[i..].join(" ");

            let cc1_known = self.has(&cc1, tone);
            if let Some(cc_try) = prefixes_longest_first(c2).map(|c| format!("{c1} {c}")).find(|a| self.has_oto(a, tone) && !cc1_known) {
                cc1 = cc_try;
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1, tone);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = format!("{c1} {c2}");
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1, tone);
            }
            self.apply_cc_fallbacks(phonemes, &mut cc1, c1, c2, tone, vt);
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1, tone);
            }
            let has_ccv = !self.phonetic_hint && (self.has(&ccv, vt) || self.has(&ccv1, vt));
            let prefers_cv =
                |this: &Self, cc1: &str| this.has(&cv, vt) || this.has_oto(&lcv, vt) || this.has_oto(&this.va(&lcv, vt), vt) && this.has_oto(cc1, vt) && !this.has_oto(&ccv, vt);
            let split_cluster = format!("{c1} {rest}");
            if current_word_cc.len() >= 2 {
                if has_ccv {
                    *base_phoneme = Some(self.af(&ccv, "dynMid", vt));
                    last_c = i;
                } else if prefers_cv(self, &cc1) {
                    *base_phoneme = Some(self.af(&lcv, "dynMid", vt));
                }
                if !self.phonetic_hint && self.has_oto(&split_cluster, tone) {
                    cc1 = split_cluster.clone();
                    last_c = i;
                }
                if self.is_glide_consonant(c2) {
                    self.glides(&cc1);
                }
            } else if current_word_cc.len() == 1 && previous_word_cc.len() == 1 {
                *base_phoneme = Some(self.af(&lcv, "dynMid", vt));
                if !self.has_oto(&cc1, tone) {
                    cc1 = format!("{c1} {c2}");
                }
            }

            if i + 1 >= last_c {
                self.try_add_phoneme(phonemes, tone, &[cc1]);
                i += 1;
                continue;
            }

            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1, tone);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = format!("{c1} {c2}");
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1, tone);
            }
            self.apply_cc_fallbacks(phonemes, &mut cc1, c1, c2, tone, vt);
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1, tone);
            }
            if current_word_cc.len() >= 2 {
                if has_ccv {
                    *base_phoneme = Some(self.af(&ccv, "dynMid", vt));
                    last_c = i;
                } else if prefers_cv(self, &cc1) {
                    *base_phoneme = Some(self.af(&lcv, "dynMid", vt));
                }
                if !self.phonetic_hint && self.has_oto(&split_cluster, tone) {
                    cc1 = split_cluster;
                }
                if self.is_glide_consonant(c2) {
                    self.glides(&cc1);
                }
            } else if current_word_cc.len() == 1 && previous_word_cc.len() == 1 {
                *base_phoneme = Some(self.af(&lcv, "dynMid", vt));
                if !self.has_oto(&cc1, tone) {
                    cc1 = format!("{c1} {c2}");
                    last_c = i;
                }
            }

            if self.has_oto(&cc1, tone) && !cc1.contains(&cc[i..].concat()) {
                phonemes.push(Some(cc1));
            } else if self.add_with_validated(phonemes, tone, cc1.clone()) {
                if cc1.contains(&cc[i + 1..].join(" ")) {
                    i += 1;
                }
            } else if previous_word_cc.contains(&cc1) != current_word_cc.contains(&cc1) {
                let validated = self.va(c1, tone);
                self.try_add_phoneme(phonemes, tone, &[cc1, c1.to_string(), validated]);
            }
            i += 1;
        }
    }
}

impl SyllableBased for ArpasingPlus {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some(match self.flavor {
            Flavor::Arpasing => "arpasing.yaml",
            Flavor::Filipino => "filipino.yaml",
        })
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(match self.flavor {
            Flavor::Arpasing => data::ARPASING_TEMPLATE,
            Flavor::Filipino => data::FILIPINO_TEMPLATE,
        })
    }

    fn enable_phoneme_tokenization(&self) -> bool {
        true
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        match self.flavor {
            Flavor::Arpasing => vec![arpabet_plus_g2p()],
            Flavor::Filipino => Vec::new(),
        }
    }

    fn init(&mut self) {
        let mut exceptions: Vec<String> = self.state.stop.iter().chain(&self.state.tap).cloned().collect();
        let mut seen = HashSet::new();
        exceptions.retain(|c| seen.insert(c.clone()));
        self.state.cons_exceptions = exceptions;
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = self.get_symbols_with_arpasing_hooks(note);
        if self.flavor == Flavor::Arpasing {
            return original;
        }
        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            return Some(hint.split(' ').filter(|s| !s.is_empty()).map(String::from).collect());
        }
        match original {
            Some(symbols) if !symbols.is_empty() => Some(symbols),
            _ => Some(self.filipino_fallback_split(&note.lyric)),
        }
    }

    fn process_syllable(&mut self, mut syllable: Syllable) -> Vec<Option<String>> {
        if self.state.tails.contains(&syllable.prev_v) {
            syllable.prev_v = String::new();
        }
        let tone = syllable.tone;
        let vt = syllable.vowel_tone;
        let prev_v = self.replace_phoneme(&syllable.prev_v, tone);
        let cc: Vec<String> = syllable.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = self.replace_phoneme(&syllable.v, vt);
        let current_word_cc: Vec<String> = syllable.current_word_cc().iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let previous_word_cc: Vec<String> =
            syllable.previous_word_cc().iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len().saturating_sub(1);
        let mut first_c = 0;

        let base_phoneme: Option<String> = if syllable.is_starting_v() {
            Some(self.af(&v, "startingV", vt))
        } else if syllable.is_vv() {
            if self.can_make_alias_extension(&syllable) {
                None
            } else {
                Some(self.process_vv(&prev_v, &v, tone, vt, &mut phonemes))
            }
        } else if syllable.is_starting_cv_with_one_consonant() {
            let c = &cc[0];
            let rcv = format!("- {c} {v}");
            let rcv1 = format!("- {c}{v}");
            if self.has(&rcv, vt) || self.has(&rcv1, vt) {
                Some(self.af(&format!("{c} {v}"), "dynStart", vt))
            } else {
                let base = self.af(&format!("{c} {v}"), "dynMid", vt);
                self.add_start_consonant(&mut phonemes, c, tone, vt);
                Some(base)
            }
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let joined = cc.concat();
            let last = &cc[cc.len() - 1];
            if self.has(&format!("- {joined} {v}"), vt) || self.has(&format!("- {joined}{v}"), vt) {
                last_c = 0;
                Some(self.af(&format!("{joined} {v}"), "dynStart", vt))
            } else {
                let base;
                if !self.phonetic_hint && (self.has(&format!("{joined} {v}"), vt) || self.has(&format!("{joined}{v}"), vt)) {
                    base = self.af(&format!("{joined} {v}"), "dynMid", vt);
                    last_c = 0;
                } else {
                    base = self.af(&format!("{last} {v}"), "dynMid", vt);
                }
                if !self.phonetic_hint {
                    for i in (2..=cc.len()).rev() {
                        let start = self.af(&cc[..i].concat(), "cc_start", vt);
                        let validated = self.va(&start, vt);
                        if self.try_add_phoneme(&mut phonemes, tone, &[start, validated]) {
                            first_c = i - 1;
                            break;
                        }
                    }
                }
                if phonemes.is_empty() {
                    let start = self.af(&cc[0], "cc_start", vt);
                    let validated = self.va(&start, vt);
                    self.try_add_phoneme(&mut phonemes, tone, &[start, validated]);
                }
                Some(base)
            }
        } else {
            Some(self.process_vcv(&syllable, &prev_v, &cc, &v, &current_word_cc, &mut phonemes, &mut last_c, &mut first_c))
        };

        let mut base_phoneme = base_phoneme;
        self.process_cc(&syllable, &cc, &v, &current_word_cc, &previous_word_cc, &mut phonemes, &mut base_phoneme, last_c, first_c);
        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let tone = ending.tone;
        let prev_v = self.replace_phoneme(&ending.prev_v, tone);
        let cc: Vec<String> = ending.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = prev_v.clone();
        let t = if ending.has_tail() { self.replace_phoneme(&ending.tail, tone) } else { "-".to_string() };
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let ending_of = |this: &Self, alias: &str| {
            let end = this.alias_format(alias, "ending", tone, "", &t);
            let validated = this.va(&end, tone);
            [end, validated]
        };

        if ending.is_ending_v() {
            if self.has(&format!("{prev_v} {t}"), tone) || self.has(&format!("{prev_v}{t}"), tone) {
                let targets = ending_of(self, &prev_v);
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            }
            return phonemes;
        }

        if ending.is_ending_vc_with_one_consonant() {
            let c = cc[0].as_str();
            if ROMAJI_EXCEPTION.contains(&c) {
                return phonemes;
            }
            let vc = format!("{prev_v} {c}");
            let vcr3 = format!("{prev_v} {c} {t}");
            let vcr4 = format!("{prev_v}{c}{t}");
            if self.has(&format!("{prev_v} {c}{t}"), tone) || self.has(&format!("{prev_v}{c} {t}"), tone) {
                let end = self.alias_format(&format!("{v} {c}"), "dynEnd", tone, "", &t);
                self.add_with_validated(&mut phonemes, tone, end);
            } else if self.has(&vcr3, tone) {
                self.add_with_validated(&mut phonemes, tone, vcr3);
            } else if self.has(&vcr4, tone) {
                self.add_with_validated(&mut phonemes, tone, vcr4);
            } else {
                if self.has(&vc, tone) {
                    self.add_with_validated(&mut phonemes, tone, vc);
                } else if let Some(vc_try) = prefixes_longest_first(c).map(|p| format!("{prev_v} {p}")).find(|a| self.has(a, tone)) {
                    self.add_with_validated(&mut phonemes, tone, vc_try);
                }
                let targets = ending_of(self, c);
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            }
            return phonemes;
        }

        let last_c = cc.len() - 1;
        let mut first_c = 0;
        let last = cc[last_c].as_str();
        // C# loops from the last consonant down, but every branch of the first pass breaks, so the
        // `i == 0` ending-vowel branch is never reached with two or more consonants.
        if !ROMAJI_EXCEPTION.contains(&cc[0].as_str()) {
            let first_two = &cc[..2];
            let vcc = format!("{v} {}{t}", first_two.concat());
            let vcc2 = format!("{v}{} {t}", first_two.join(" "));
            let vcc3 = format!("{v}{}", first_two.join(" "));
            let vcc4 = format!("{v} {}", first_two.concat());
            let vc = format!("{v} {}", cc[0]);
            let has_or_single_validated =
                |this: &Self, alias: &str| this.has_oto(alias, tone) || this.has_oto(&this.va(alias, tone), tone) && last_c == 1;
            let only_validated = |this: &Self, alias: &str| !this.has_oto(alias, tone) && this.has_oto(&this.va(alias, tone), tone);
            let add_last_ending = |this: &Self, phonemes: &mut Vec<Option<String>>, cluster: &str| {
                if cluster.ends_with(last) && last_c == 1 && this.state.consonants.iter().any(|c| c == last) {
                    let targets = ending_of(this, last);
                    this.try_add_phoneme(phonemes, tone, &targets);
                }
            };
            if has_or_single_validated(self, &vcc) {
                self.add_with_validated(&mut phonemes, tone, vcc);
                first_c = 1;
            } else if has_or_single_validated(self, &vcc2) {
                self.add_with_validated(&mut phonemes, tone, vcc2);
                first_c = 1;
            } else if !self.phonetic_hint && self.has(&vcc3, tone) {
                self.add_with_validated(&mut phonemes, tone, vcc3.clone());
                add_last_ending(self, &mut phonemes, &vcc3);
                first_c = 1;
            } else if !self.phonetic_hint && self.has(&vcc4, tone) {
                self.add_with_validated(&mut phonemes, tone, vcc4.clone());
                add_last_ending(self, &mut phonemes, &vcc4);
                first_c = 1;
            } else if self.has_oto(&vcc, tone) && !self.has_oto(&self.va(&vcc, tone), tone)
                || only_validated(self, &vcc2)
                || only_validated(self, &vcc3)
                || only_validated(self, &vcc4)
            {
                self.add_with_validated(&mut phonemes, tone, vc);
            } else if let Some(vc_try) = prefixes_longest_first(&cc[0]).map(|p| format!("{prev_v} {p}")).find(|a| self.has(a, tone)) {
                self.add_with_validated(&mut phonemes, tone, vc_try);
            }
        }

        let mut i = first_c;
        while i < last_c {
            let remaining = cc.len() - i;
            if !self.phonetic_hint && remaining >= 2 && self.add_ending_cluster(&mut phonemes, &cc, i, tone, &t) {
                i += remaining;
                continue;
            }

            let (c1, c2) = (cc[i].as_str(), cc[i + 1].as_str());
            let pair = format!("{c1} {c2}");
            let mut cc1 = pair.clone();
            let pair_known = self.has(&cc1, tone);
            if let Some(cc_try) = prefixes_longest_first(c2).map(|c| format!("{c1} {c}")).find(|a| self.has_oto(a, tone) && !pair_known) {
                cc1 = cc_try;
            }
            let has_cc1 = self.has(&cc1, tone) || self.has(&pair, tone);
            let c1_fallback = |this: &Self| {
                let end_b = this.af(c1, "cc_endB", tone);
                [this.va(&end_b, tone), end_b, format!("{c1} {t}"), c1.to_string()]
            };
            let c2_ending = |this: &Self| {
                let end = this.alias_format(c2, "ending", tone, "", &t);
                [this.va(&end, tone), end, format!("{c2} {t}"), this.va(&format!("{c2} {t}"), tone), c2.to_string()]
            };
            let pair_targets = |this: &Self| [cc1.clone(), this.va(&cc1, tone), pair.clone(), this.va(&pair, tone)];
            if i + 2 < cc.len() {
                let targets = if has_cc1 { pair_targets(self).to_vec() } else { c1_fallback(self).to_vec() };
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            } else {
                let first = if has_cc1 { pair_targets(self).to_vec() } else { c1_fallback(self).to_vec() };
                self.try_add_phoneme(&mut phonemes, tone, &first);
                let second = c2_ending(self);
                self.try_add_phoneme(&mut phonemes, tone, &second);
            }
            i += 1;
        }
        phonemes
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        let replace_all = |table: &[(&str, &str)]| {
            let mut by_length: Vec<&(&str, &str)> = table.iter().collect();
            by_length.sort_by_key(|(from, _)| Reverse(from.len()));
            by_length
                .into_iter()
                .filter(|(from, _)| !suppressed.contains(*from))
                .fold(alias.to_string(), |current, (from, to)| current.replace(from, to))
        };
        for table in [&MISSING_V_PHONEMES[..], &MISSING_C_PHONEMES[..]] {
            let replaced = replace_all(table);
            if replaced != alias && self.has_oto(&replaced, tone) {
                return Some(replaced);
            }
        }
        let contextual = self.apply_contextual_fallbacks(alias, tone, suppressed);
        (contextual != alias).then_some(contextual)
    }

    fn sync_attributes(&self, notes: &[Note], symbols: &[Option<String>], start: usize, attrs: &mut Vec<PhonemeAttributes>) {
        let Some(singer) = self.state.singer.clone().filter(|s| s.loaded()) else {
            return;
        };
        if symbols.is_empty() || notes.is_empty() {
            return;
        }
        let tone = notes[0].tone;
        let count = symbols.len();
        let current = self.unote_at(notes[0].position);
        let prev_note = current.filter(|&i| i > 0).map(|i| &self.unotes[i - 1]);
        let next_note = current.and_then(|i| self.unotes.get(i + 1));
        let note_start = notes[0].position;
        let note_end = notes[notes.len() - 1].end();
        let is_phrase_start = prev_note.is_none_or(|p| note_start > p.position + p.duration + 10);
        let is_phrase_end = next_note.is_none_or(|n| n.position > note_end + 10);
        if is_phrase_start {
            *self.running_oto.borrow_mut() = None;
        }

        let attr_at = |global: i32| attrs.iter().find(|a| a.index == global).cloned().unwrap_or_default();
        let mut chunks = Vec::with_capacity(count);
        let mut candidates_per_phoneme = Vec::with_capacity(count);
        for (i, symbol) in symbols.iter().enumerate() {
            let attr = attr_at((start + i) as i32);
            let clean = self.get_pure_alias(symbol.as_deref().unwrap_or(""), &singer);
            chunks.push(format_for_chunking(&clean));
            let color = attr.voice_color.clone().unwrap_or_default();
            let shift_tone = tone + attr.tone_shift.unwrap_or(0);
            let manual = attr
                .alternate
                .and_then(|alt| Self::mapped_oto(&singer, &clean.to_lowercase(), alt, shift_tone, &color).map(|oto| (alt, oto)));
            candidates_per_phoneme.push(match manual {
                Some((alt, oto)) => vec![AltCandidate::from_oto(alt, oto)],
                None => Self::candidates(&clean, &singer, shift_tone, &color),
            });
        }

        let running = self.running_oto.borrow().clone();
        let initial_prev = running.filter(|_| !is_phrase_start).map(|oto| {
            let chunk = format_for_chunking(&self.get_pure_alias(&oto.alias, &singer));
            (AltCandidate::from_oto(0, oto), chunk)
        });
        let next_candidates = next_note.filter(|_| !is_phrase_end).and_then(|next| {
            let first = self.next_note_symbols.as_ref()?.first()?;
            let clean = self.get_pure_alias(first, &singer);
            Some((Self::candidates(&clean, &singer, next.tone, ""), format_for_chunking(&clean)))
        });

        let mut scores: Vec<Vec<i64>> = Vec::with_capacity(count);
        let mut parents: Vec<Vec<usize>> = Vec::with_capacity(count);
        let (initial, initial_chunk) = match &initial_prev {
            Some((candidate, chunk)) => (Some(candidate), chunk.as_str()),
            None => (None, ""),
        };
        scores.push(candidates_per_phoneme[0].iter().map(|c| score_transition(c, initial, &chunks[0], initial_chunk)).collect());
        parents.push(vec![0; candidates_per_phoneme[0].len()]);
        for i in 1..count {
            let (row, parent): (Vec<i64>, Vec<usize>) = candidates_per_phoneme[i]
                .iter()
                .map(|curr| {
                    let mut best = (i64::MIN, 0);
                    for (prev_index, prev) in candidates_per_phoneme[i - 1].iter().enumerate() {
                        let total = scores[i - 1][prev_index] + score_transition(curr, Some(prev), &chunks[i], &chunks[i - 1]);
                        if total > best.0 {
                            best = (total, prev_index);
                        }
                    }
                    best
                })
                .unzip();
            scores.push(row);
            parents.push(parent);
        }
        if let Some((next_candidates, next_chunk)) = &next_candidates {
            for (c, curr) in candidates_per_phoneme[count - 1].iter().enumerate() {
                let bonus = next_candidates
                    .iter()
                    .map(|next| score_transition(next, Some(curr), next_chunk, &chunks[count - 1]))
                    .fold(0, i64::max);
                scores[count - 1][c] += bonus;
            }
        }

        let mut best_end = 0;
        let mut highest = i64::MIN;
        for (c, &score) in scores[count - 1].iter().enumerate() {
            if score > highest {
                highest = score;
                best_end = c;
            }
        }
        let mut picks = vec![0; count];
        let mut track = best_end;
        for i in (0..count).rev() {
            picks[i] = track;
            track = parents[i][track];
        }

        for i in 0..count {
            let global = (start + i) as i32;
            let existing = attrs.iter().position(|a| a.index == global);
            let mut attr = existing.map(|e| attrs[e].clone()).unwrap_or(PhonemeAttributes { index: global, ..Default::default() });
            let candidates = &candidates_per_phoneme[i];
            let chosen = &candidates[picks[i].min(candidates.len() - 1)];
            if attr.alternate.is_none() && chosen.alt > 0 {
                attr.alternate = Some(chosen.alt);
            }
            if let Some(oto) = &chosen.oto {
                *self.running_oto.borrow_mut() = Some(oto.clone());
            }
            match existing {
                Some(e) => attrs[e] = attr,
                None => attrs.push(attr),
            }
        }
        if is_phrase_end {
            *self.running_oto.borrow_mut() = None;
        }
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        let oto_length = self.get_transition_basic_length_ms_by_oto(alias, tone, attr);
        let mut overrides: Vec<(&String, &f64)> = self.state.phoneme_overrides.iter().collect();
        overrides.sort_by_key(|(symbol, _)| Reverse(symbol.chars().count()));
        match overrides.into_iter().find(|(symbol, _)| contains_standalone_symbol(alias, symbol)) {
            Some((_, value)) => self.get_transition_basic_length_ms_by_constant() * value,
            None => oto_length,
        }
    }
}

impl ArpasingPlus {
    fn process_vv(&mut self, prev_v: &str, v: &str, tone: i32, vt: i32, phonemes: &mut Vec<Option<String>>) -> String {
        let vv_space = format!("{prev_v} {v}");
        let vv_no_space = format!("{prev_v}{v}");
        for vv in [&vv_space, &vv_no_space] {
            if let Some(found) = self.existing_or_validated(vv, vt) {
                return found;
            }
        }
        let rest_fallback = |this: &Self, phonemes: &mut Vec<Option<String>>| {
            let base = this.va(&this.af(&format!("- {v}"), "dynMid", vt), vt);
            phonemes.push(Some(this.va(&this.af(&format!("{prev_v} -"), "dynMid", tone), tone)));
            base
        };

        let split = self.state.diphthong_splits.get(prev_v).cloned();
        let tail = self.state.diphthong_tails.get(prev_v).cloned();
        if split.is_none() && tail.is_none() {
            return self.existing_or_validated(v, vt).unwrap_or_else(|| rest_fallback(self, phonemes));
        }
        let cv = match (split, tail) {
            (Some(split), _) => {
                let part = |index: usize| split.get(index).map(|s| s.replace("{v}", v)).unwrap_or_default();
                let vc = self.alias_format(&part(0), "vcEx", tone, prev_v, "-");
                let cv = self.af(&part(1), "dynMid", vt);
                self.add_with_validated(phonemes, tone, vc);
                cv
            }
            (None, Some(tail)) => {
                let vc_space = self.alias_format(&format!("{prev_v} {tail}"), "vcEx", tone, prev_v, "-");
                let vc_no_space = self.alias_format(&format!("{prev_v}{tail}"), "vcEx", tone, prev_v, "-");
                let targets = [vc_space.clone(), self.va(&vc_space, tone), vc_no_space.clone(), self.va(&vc_no_space, tone)];
                self.try_add_phoneme(phonemes, tone, &targets);
                self.af(&format!("{tail} {v}"), "dynMid", vt)
            }
            (None, None) => unreachable!("handled above"),
        };
        self.existing_or_validated(&cv, vt)
            .or_else(|| self.existing_or_validated(v, vt))
            .unwrap_or_else(|| rest_fallback(self, phonemes))
    }

    /// Tries `[ccc-]`, `[c cc-]`, `[cc c-]`, `[cc-]` and `[c c-]` for the consonants that end the word.
    fn add_ending_cluster(&self, phonemes: &mut Vec<Option<String>>, cc: &[String], i: usize, tone: i32, t: &str) -> bool {
        let remaining = cc.len() - i;
        for cluster_length in (2..=remaining.min(3)).rev() {
            if i + cluster_length != cc.len() {
                continue;
            }
            let cluster = &cc[i..i + cluster_length];
            let mut patterns = vec![cluster.concat()];
            if cluster_length == 3 {
                patterns.push(format!("{} {}{}", cluster[0], cluster[1], cluster[2]));
                patterns.push(format!("{}{} {}", cluster[0], cluster[1], cluster[2]));
                patterns.push(format!("{} {} {}", cluster[0], cluster[1], cluster[2]));
            } else {
                patterns.push(format!("{} {}", cluster[0], cluster[1]));
            }
            for pattern in &patterns {
                for hyphen in [t.to_string(), format!(" {t}")] {
                    if self.add_with_validated(phonemes, tone, format!("{pattern}{hyphen}")) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// The C# class overrides `SetUp` to read the part notes for automatic alternates, so the
/// syllable-based core is wrapped.
pub struct ArpasingPlusPhonemizer {
    inner: SyllableBasedPhonemizer<ArpasingPlus>,
    reads_part_notes: bool,
}

impl ArpasingPlusPhonemizer {
    pub fn arpasing_plus() -> Self {
        ArpasingPlusPhonemizer { inner: SyllableBasedPhonemizer(ArpasingPlus::new(Flavor::Arpasing)), reads_part_notes: true }
    }

    pub fn filipino() -> Self {
        ArpasingPlusPhonemizer { inner: SyllableBasedPhonemizer(ArpasingPlus::new(Flavor::Filipino)), reads_part_notes: true }
    }

    /// Like the C# test fixture, whose project has no parts: no part notes, so every note is its
    /// own phrase for automatic alternates.
    #[cfg(test)]
    pub(crate) fn arpasing_plus_without_part_notes() -> Self {
        ArpasingPlusPhonemizer { reads_part_notes: false, ..Self::arpasing_plus() }
    }
}

impl Phonemizer for ArpasingPlusPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.inner.set_singer(singer)
    }

    fn set_up(&mut self, notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.inner.set_up(notes, ctx)?;
        if !self.reads_part_notes {
            return Ok(());
        }
        let mut unotes: Vec<PartNote> = notes
            .iter()
            .flatten()
            .map(|n| PartNote { lyric: n.lyric.clone(), tone: n.tone, position: n.position, duration: n.duration })
            .collect();
        unotes.sort_by_key(|n| n.position);
        self.inner.0.unotes = unotes;
        Ok(())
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
        let core = &mut self.inner.0;
        let next_note = core.unote_at(notes[0].position).and_then(|i| core.unotes.get(i + 1)).cloned();
        // `SyncAttributes` cannot borrow the phonemizer mutably, so the next note's symbols, which
        // C# computes there through the base `GetSymbols`, are prepared before processing.
        core.next_note_symbols = next_note.and_then(|n| {
            let note = Note { lyric: n.lyric, tone: n.tone, ..Default::default() };
            default_get_symbols(core, &note)
        });
        self.inner.process(notes, prev, next, prev_neighbour, next_neighbour, prevs, ctx)
    }
}
