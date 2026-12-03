//! `KoreanCVCCVPhonemizer`: picks CV and VC aliases from a table indexed by the previous final consonant
//! and the next initial consonant. Aliases go out unmapped (legacy mapping).

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Phoneme, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use crate::base::korean::{
    convert_romaji_note_to_hangeul, index_error, render_phonetic_hint, require_singer, KoreanInput,
    KoreanPhonemizer, KoreanProcess,
};

const INITIAL_CONSONANTS: [char; 19] =
    ['ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];
const VOWELS_TABLE: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
/// A full-width space stands for "no final consonant".
const LAST_CONSONANTS_TABLE: [char; 28] = [
    '　', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ',
    'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];
/// ㅣ comes first, and C# tests `IndexOf(...) > 0`, so it does not count as a y vowel.
const Y_VOWELS_TABLE: [char; 6] = ['ㅣ', 'ㅑ', 'ㅖ', 'ㅛ', 'ㅠ', 'ㅕ'];

/// `SeparateHangul` only splits up to U+D79F although the lyric checks accept up to 힣.
const SEPARABLE_START: u16 = 0xAC00;
const SEPARABLE_END: u16 = 0xD79F;
const HANGEUL_START: u16 = '가' as u16;
const HANGEUL_END: u16 = '힣' as u16;

#[derive(Clone, Copy)]
enum TypeFlag {
    VcCv,
    VrcCv,
    VcRcv,
    VcNcv,
    VcNrcv,
    VrcNcv,
    VcCvAddedY,
    VccCv,
    VccCvAddedY,
    VcCcv,
    VcCcvAddedY,
    Vcv,
    Cv,
}

use TypeFlag::*;

/// Rows for finals pronounced as stops: only the ㅅ, ㅆ and ㅇ columns differ.
const fn stop_row(before_s: TypeFlag, before_ss: TypeFlag, before_ieung: TypeFlag) -> [TypeFlag; 19] {
    [
        VcNcv, VcCv, VcNcv, VcNcv, VcCv, VcNcv, VcNcv, VcNcv, VcCv, before_s, before_ss, before_ieung, VcNcv, VcCv, VcCv,
        VcCv, VcCv, VcCv, VcNcv,
    ]
}

/// Rows for finals pronounced as sonorants: only the ㅆ and ㅇ columns differ.
const fn sonorant_row(before_ss: TypeFlag, before_ieung: TypeFlag) -> [TypeFlag; 19] {
    [
        VcCcv, VccCv, VcCcv, VcCcv, VcCcv, VcCcv, VcCcv, VcCcv, VccCv, VcCcv, before_ss, before_ieung, VcCcv, VccCv, VccCv,
        VccCv, VccCv, VccCv, VcCcv,
    ]
}

/// `typeTable[previous final, next initial]`, rows in `LAST_CONSONANTS_TABLE` order.
const TYPE_TABLE: [[TypeFlag; 19]; 28] = [
    [
        Vcv, VrcCv, Vcv, Vcv, VrcCv, Vcv, Vcv, Vcv, VrcCv, Vcv, VcCvAddedY, Vcv, Vcv, VrcCv, VrcCv, VrcCv, VrcCv, VrcCv, Vcv,
    ],
    stop_row(VccCvAddedY, VccCvAddedY, Cv),
    stop_row(VccCvAddedY, VccCvAddedY, VcRcv),
    stop_row(VccCvAddedY, VccCvAddedY, VcNrcv),
    sonorant_row(VccCvAddedY, Cv),
    sonorant_row(VccCvAddedY, Cv),
    sonorant_row(VccCvAddedY, Cv),
    stop_row(VcCv, VcCvAddedY, Cv),
    sonorant_row(VcCcvAddedY, Cv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, VcNrcv),
    sonorant_row(VcCcvAddedY, Cv),
    stop_row(VccCv, VccCvAddedY, Cv),
    stop_row(VccCv, VccCvAddedY, VcNrcv),
    stop_row(VcCv, VcCvAddedY, Cv),
    [
        VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv, VcRcv, VrcNcv, VrcNcv,
        VrcNcv, VrcNcv, VrcNcv, VrcNcv, VrcNcv,
    ],
    [
        VcCcv, VccCv, VccCv, VcCcv, VcCcv, VccCv, VcCcv, VcCcv, VcCv, VccCv, VccCvAddedY, VcCcv, VcCcv, VcCv, VccCv,
        VccCv, VccCv, VccCv, VcCcv,
    ],
    stop_row(VccCv, VcCvAddedY, Cv),
    stop_row(VccCv, VcCvAddedY, Cv),
    stop_row(VccCv, VcCvAddedY, VcNrcv),
    stop_row(VccCv, VcCvAddedY, VcNrcv),
    stop_row(VccCv, VccCvAddedY, VcNrcv),
    stop_row(VcCv, VcCvAddedY, Cv),
];

const CONTINUOUS_INITIAL_CONSONANTS: [&str; 19] = [
    "g=ㄱ,ㄺ", "gg=ㄲ", "n=ㄴ,ㄵ,ㄶ", "d=ㄷ", "dd=ㄸ", "r=ㄹ", "m=ㅁ,ㄻ", "b=ㅂ,ㄼ", "bb=ㅃ", "s=ㅅ,ㅄ,ㄽ,ㄳ", "ss=ㅆ", "=ㅇ",
    "j=ㅈ", "jj=ㅉ", "ch=ㅊ", "k=ㅋ", "t=ㅌ", "p=ㅍ,ㄿ", "h=ㅎ,ㅀ",
];
const CCV_CONTINUOUS_INITIAL_CONSONANTS: [&str; 19] = [
    "g=ㄱ", "gg=ㄲ", "n=ㄴ", "d=ㄷ", "dd=ㄸ", "l=ㄹ,ㄺ,ㄼ,ㄻ,ㄽ,ㄾ,ㄿ,ㅀ", "m=ㅁ", "b=ㅂ", "bb=ㅃ", "s=ㅅ", "ss=ㅆ", "=ㅇ", "j=ㅈ",
    "jj=ㅉ", "ch=ㅊ", "k=ㅋ", "t=ㅌ", "p=ㅍ", "h=ㅎ",
];
const VRC_CONTINUOUS_INITIAL_CONSONANTS: [&str; 14] = [
    "gg=ㄱ,ㄲ", "n=ㄴ,ㄵ,ㄶ", "dd=ㄷ,ㄸ", "r=ㄹ", "m=ㅁ", "d=ㅎ", "bb=ㅂ,ㅃ", "ss=ㅅ,ㅆ", "=ㅇ", "jj=ㅈ,ㅉ", "ch=ㅊ", "k=ㅋ", "t=ㅌ",
    "p=ㅍ",
];
const VOWELS: [&str; 17] = [
    "a=ㅏ", "ya=ㅑ", "eo=ㅓ", "yeo=ㅕ", "o=ㅗ", "yo=ㅛ", "u=ㅜ", "yu=ㅠ", "eu=ㅡ", "i=ㅣ", "e=ㅔ,ㅐ", "ye=ㅖ,ㅒ", "eui=ㅢ",
    "wa=ㅘ", "weo=ㅝ", "we=ㅞ,ㅙ,ㅚ", "wi=ㅟ",
];
const SUBSEQUENT_VOWELS: [&str; 7] =
    ["a=ㅏ,ㅑ,ㅘ", "eo=ㅓ,ㅕ,ㅝ", "o=ㅗ,ㅛ", "u=ㅜ,ㅠ", "eu=ㅡ", "e=ㅔ,ㅐ,ㅞ,ㅙ,ㅚ,ㅖ,ㅒ", "i=ㅣ,ㅢ,ㅟ"];
const LAST_CONSONANTS: [&str; 8] =
    ["K=ㄱ,ㅋ,ㄲ,ㄳ", "T=ㅅ,ㅈ,ㅌ,ㄷ,ㅆ,ㅎ,ㅊ,ㄸ", "P=ㅂ,ㅍ,ㅃ,ㅄ", "m=ㅁ", "n=ㄴ,ㄵ", "ng=ㅇ", "l=ㄹ,ㄺ,ㄻ,ㄼ,ㄽ,ㄾ,ㄿ,ㅀ", "-=　"];
const VC_LAST_CONSONANTS: [&str; 8] = [
    "k=ㄱ,ㅋ,ㄲ,ㄳ", "t=ㅅ,ㅈ,ㅌ,ㄸ,ㅊ,ㅉ,ㄷ,ㅎ", "p=ㅍ,ㅃ,ㅂ,ㅄ", "m=ㅁ", "n=ㄴ,ㄵ,ㄶ", "ng=ㅇ", "l=ㄹ,ㄺ,ㄻ,ㄼ,ㄽ,ㄾ,ㄿ,ㅀ", "ss=ㅆ",
];
const VRC_LAST_CONSONANTS: [&str; 7] =
    ["k=ㄱ,ㅋ,ㄲ,ㄳ", "t=ㅅ,ㅈ,ㅌ,ㄸ,ㅊ,ㅉ,ㄷ,ㅎ,ㅆ", "p=ㅍ,ㅃ,ㅂ,ㅄ", "m=ㅁ", "n=ㄴ,ㄵ,ㄶ", "ng=ㅇ", "l=ㄹ,ㄺ,ㄻ,ㄼ,ㄽ,ㄾ,ㄿ,ㅀ"];

struct JamoLookup(HashMap<char, &'static str>);

impl JamoLookup {
    fn new(lines: &[&'static str]) -> Self {
        JamoLookup(
            lines
                .iter()
                .flat_map(|line| {
                    let (target, sources) = line.split_once('=').expect("static table");
                    sources.split(',').map(move |source| (source.chars().next().expect("static table"), target))
                })
                .collect(),
        )
    }

    /// `TryGetValue`, where a miss formats as an empty string.
    fn get(&self, jamo: char) -> &'static str {
        self.0.get(&jamo).copied().unwrap_or("")
    }
}

static INITIAL_CONSONANT_LOOKUP: Lazy<JamoLookup> = Lazy::new(|| JamoLookup::new(&CONTINUOUS_INITIAL_CONSONANTS));
static CCV_INITIAL_CONSONANT_LOOKUP: Lazy<JamoLookup> =
    Lazy::new(|| JamoLookup::new(&CCV_CONTINUOUS_INITIAL_CONSONANTS));
static VRC_INITIAL_CONSONANT_LOOKUP: Lazy<JamoLookup> =
    Lazy::new(|| JamoLookup::new(&VRC_CONTINUOUS_INITIAL_CONSONANTS));
static VOWEL_LOOKUP: Lazy<JamoLookup> = Lazy::new(|| JamoLookup::new(&VOWELS));
static SUBSEQUENT_VOWEL_LOOKUP: Lazy<JamoLookup> = Lazy::new(|| JamoLookup::new(&SUBSEQUENT_VOWELS));
static LAST_CONSONANTS_LOOKUP: Lazy<JamoLookup> = Lazy::new(|| JamoLookup::new(&LAST_CONSONANTS));
static VC_LAST_CONSONANTS_LOOKUP: Lazy<JamoLookup> = Lazy::new(|| JamoLookup::new(&VC_LAST_CONSONANTS));
static VRC_LAST_CONSONANTS_LOOKUP: Lazy<JamoLookup> = Lazy::new(|| JamoLookup::new(&VRC_LAST_CONSONANTS));

#[derive(Clone, Copy)]
struct Letters {
    initial: char,
    vowel: char,
    last: char,
}

/// The jamo of a lyric's first UTF-16 unit when it lies in 가..힣. 힠..힣 make C# index past the
/// single letter `SeparateHangul` returns for them, which fails whatever the neighbours are.
fn hangeul_letters(lyric: &str) -> anyhow::Result<Option<Letters>> {
    let first = lyric.encode_utf16().next().ok_or_else(index_error)?;
    if !(HANGEUL_START..=HANGEUL_END).contains(&first) {
        return Ok(None);
    }
    if first > SEPARABLE_END {
        return Err(index_error());
    }
    let index = (first - SEPARABLE_START) as usize;
    Ok(Some(Letters {
        initial: INITIAL_CONSONANTS[index / (21 * 28)],
        vowel: VOWELS_TABLE[index % (21 * 28) / 28],
        last: LAST_CONSONANTS_TABLE[index % 28],
    }))
}

fn type_between(last: char, initial: char) -> TypeFlag {
    let row = LAST_CONSONANTS_TABLE.iter().position(|c| *c == last).expect("jamo from the table");
    let column = INITIAL_CONSONANTS.iter().position(|c| *c == initial).expect("jamo from the table");
    TYPE_TABLE[row][column]
}

fn cv_alias(prev: Option<Letters>, current: Letters) -> String {
    let consonant = INITIAL_CONSONANT_LOOKUP.get(current.initial);
    let vowel = VOWEL_LOOKUP.get(current.vowel);
    let Some(prev) = prev else {
        return format!("- {consonant}{vowel}");
    };
    let ccv_consonant = CCV_INITIAL_CONSONANT_LOOKUP.get(current.initial);
    let prev_last_as_initial = INITIAL_CONSONANT_LOOKUP.get(prev.last);
    let prev_subsequent_vowel = SUBSEQUENT_VOWEL_LOOKUP.get(prev.vowel);
    match type_between(prev.last, current.initial) {
        VccCv | VcCv | VrcCv | VcCvAddedY => format!("{consonant}{vowel}"),
        VccCvAddedY => format!("ss{vowel}"),
        VcCcv => format!("{} {ccv_consonant}{vowel}", LAST_CONSONANTS_LOOKUP.get(prev.last)),
        VcCcvAddedY => format!("{ccv_consonant}{vowel}"),
        VcNcv => format!("- {ccv_consonant}{vowel}"),
        VcNrcv => format!("- {prev_last_as_initial}{vowel}"),
        VrcNcv => format!("- {}{vowel}", VRC_INITIAL_CONSONANT_LOOKUP.get(current.initial)),
        VcRcv => format!("{prev_last_as_initial}{vowel}"),
        Vcv => format!("{prev_subsequent_vowel} {consonant}{vowel}"),
        Cv => format!("{prev_subsequent_vowel} {prev_last_as_initial}{vowel}"),
    }
}

fn ending_phoneme(current: Letters, next: Option<Letters>, total_duration: i32) -> Option<Phoneme> {
    let subsequent_vowel = SUBSEQUENT_VOWEL_LOOKUP.get(current.vowel);
    let Some(next) = next else {
        let last = LAST_CONSONANTS_LOOKUP.get(current.last);
        return Some(Phoneme::new(format!("{subsequent_vowel} {last}"), total_duration - 60));
    };
    let vc_position = total_duration - (total_duration / 3).min(120);
    let next_has_y_vowel = Y_VOWELS_TABLE.iter().position(|c| *c == next.vowel).is_some_and(|i| i > 0);
    let next_vc_consonant = VC_LAST_CONSONANTS_LOOKUP.get(next.initial);
    let current_vc_last = VC_LAST_CONSONANTS_LOOKUP.get(current.last);
    let alias = match type_between(current.last, next.initial) {
        VccCv => format!("{subsequent_vowel}{} {next_vc_consonant}", LAST_CONSONANTS_LOOKUP.get(current.last)),
        VccCvAddedY if next_has_y_vowel => format!("{subsequent_vowel}{current_vc_last} sy"),
        VccCvAddedY => format!("{subsequent_vowel}{current_vc_last} s"),
        VcCcvAddedY if next_has_y_vowel => {
            format!("{subsequent_vowel} {}y", INITIAL_CONSONANT_LOOKUP.get(next.initial))
        }
        VcCcv | VcCcvAddedY | VcNcv | VcNrcv | VcCv | VcRcv => format!("{subsequent_vowel} {current_vc_last}"),
        VrcNcv => format!("{subsequent_vowel} {}", LAST_CONSONANTS_LOOKUP.get(current.last)),
        VrcCv => {
            let alias = format!("{subsequent_vowel} {}", VRC_LAST_CONSONANTS_LOOKUP.get(next.initial));
            return Some(Phoneme::new(alias, total_duration - (total_duration / 4).min(100)));
        }
        VcCvAddedY if next_has_y_vowel => format!("{subsequent_vowel} {next_vc_consonant}y"),
        VcCvAddedY => format!("{subsequent_vowel} {next_vc_consonant}"),
        Cv => return None,
        Vcv => return None,
    };
    Some(Phoneme::new(alias, vc_position))
}

#[derive(Default)]
pub struct KoreanCvccv {
    singer: Option<SingerRef>,
}

pub type KoreanCvccvPhonemizer = KoreanPhonemizer<KoreanCvccv>;

impl KoreanProcess for KoreanCvccv {
    const ROMANIZES_LYRICS: bool = true;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        self.singer = singer;
    }

    fn legacy_mapping(&self) -> bool {
        true
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        let total_duration = input.total_duration();
        if input.note().phonetic_hint.is_some() {
            let singer = require_singer(&self.singer)?;
            if let Some(result) = render_phonetic_hint(singer, input.note(), total_duration, ctx) {
                return Ok(result);
            }
        }

        let prev_neighbour = input.prev_neighbour.as_deref();
        let next_neighbour = input.next_neighbour.as_deref();
        let (current_lyric, prev_lyric, next_lyric) =
            match convert_romaji_note_to_hangeul(&input.notes, prev_neighbour, next_neighbour)? {
                Some(conversion) => {
                    let lyric = conversion.notes[0].lyric.clone();
                    input.converted_lyric = Some(lyric.clone());
                    (lyric, conversion.prev_lyric.flatten(), conversion.next_lyric.flatten())
                }
                None => (
                    input.note().lyric.clone(),
                    prev_neighbour.map(|n| n.lyric.clone()),
                    next_neighbour.map(|n| n.lyric.clone()),
                ),
            };

        let Some(current) = hangeul_letters(&current_lyric)? else {
            return Ok(PhonemizerResult::simple(current_lyric));
        };
        let prev = prev_lyric.as_deref().map(hangeul_letters).transpose()?.flatten();
        let mut phonemes = vec![Phoneme::new(cv_alias(prev, current), 0)];
        let next = next_lyric.as_deref().map(hangeul_letters).transpose()?.flatten();
        phonemes.extend(ending_phoneme(current, next, total_duration));
        Ok(PhonemizerResult { phonemes })
    }
}
