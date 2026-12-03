//! `KoreanVCVPhonemizer`.

use std::sync::Arc;

use openutau_core::api::{Note, Phoneme, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, UOto};

use crate::base::korean::{
    convert_romaji_note_to_hangeul, index_error, is_korean_romaji, null_reference_error, try_parse_korean_romaji,
    KoreanInput, KoreanPhonemizer, KoreanProcess,
};
use crate::base::{alt_suffix, attr_at, mapped_oto};
use crate::util::to_upper_invariant;

const INITIALS: [&str; 19] = ["g", "gg", "n", "d", "dd", "r", "m", "b", "bb", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
const MEDIALS: [&str; 21] = [
    "a", "e", "ya", "ye", "eo", "e", "yeo", "ye", "o", "wa", "we", "we", "yo", "u", "weo", "we", "wi", "yu", "eu", "eui", "i",
];
/// Final sounds in Unicode order, followed by the end breaths H, B and bre.
const FINALS: [&str; 31] = [
    "", "k", "k", "k", "n", "n", "n", "t", "l", "l", "l", "l", "l", "l", "l", "l", "m", "p", "p", "t", "t", "ng", "t", "t", "k",
    "t", "p", "t", "", "", "",
];
const SONORANTS: [&str; 4] = ["n", "m", "ng", "l"];
/// English sounds for phonetic hints, and alternate romanizations of ㄲ, ㄸ and ㅃ.
const EXTRAS: [&str; 9] = ["f", "v", "th", "dh", "z", "rr", "kk", "pp", "tt"];
const END_LYRICS: [&str; 6] = ["R", "R2", "-", "H", "B", "bre"];

const VCV_TABLES: ImfTables = ImfTables {
    initials: &INITIALS,
    medials: &MEDIALS,
    finals: &FINALS,
    extras: &EXTRAS,
    normalizes_hint: true,
};

/// C# accepts up to U+D7AF, past 힣; those code points then fail in `GetIMF`.
const SYLLABLE_START: u16 = 44032;
const SYLLABLE_END: u16 = 55215;

/// The romanization tables behind `GetIMF`, `GetIMFFromHint` and `GetLastSoundOfAlias`, which
/// `KOtoJAPhonemizer` copies with its own tables.
pub(super) struct ImfTables {
    pub initials: &'static [&'static str],
    pub medials: &'static [&'static str],
    pub finals: &'static [&'static str],
    pub extras: &'static [&'static str],
    /// Whether hint vowels like `ae` and `ui` are rewritten to the table spelling.
    pub normalizes_hint: bool,
}

impl ImfTables {
    /// `GetIMF`: romanized initial, medial and final of the syllable in the first UTF-16 unit.
    pub fn get_imf(&self, syllable: &str) -> anyhow::Result<[String; 3]> {
        let code = syllable.encode_utf16().next().ok_or_else(index_error)?;
        let index = i32::from(code) - i32::from(SYLLABLE_START);
        let at = |table: &[&str], i: i32| usize::try_from(i).ok().and_then(|i| table.get(i)).map(|s| s.to_string());
        let (initial, medial, last) = (index / 588, index % 588 / 28, index % 28);
        Ok([
            at(self.initials, initial).ok_or_else(index_error)?,
            at(self.medials, medial).ok_or_else(index_error)?,
            at(self.finals, last).ok_or_else(index_error)?,
        ])
    }

    /// `GetIMFFromHint`: a hint written as space separated initial, medial and final.
    pub fn get_imf_from_hint(&self, hint: &str) -> anyhow::Result<[String; 3]> {
        let parts: Vec<&str> = hint.split(' ').collect();
        let is_initial = self.initials.contains(&parts[0]) || self.extras.contains(&parts[0]);
        let mut initial = if is_initial { parts[0].to_string() } else { String::new() };
        let mut medial = if initial.is_empty() { parts[0] } else { *parts.get(1).ok_or_else(index_error)? }.to_string();
        let has_final = parts.len() > 2 || (parts.len() == 2 && initial.is_empty());
        let last = if has_final { parts[parts.len() - 1].to_string() } else { String::new() };
        if !self.normalizes_hint {
            return Ok([initial, medial, last]);
        }

        if matches!(initial.as_str(), "kk" | "pp" | "tt") {
            initial = initial.replace('k', "g").replace('p', "b").replace('t', "d");
        }
        if medial == "oe" || medial == "oi" {
            medial = "we".to_string();
        }
        if medial == "ui" {
            medial = "eui".to_string();
        }
        if matches!(medial.as_str(), "ae" | "wae" | "yae") {
            medial = medial.replace("ae", "e");
        }
        Ok([initial, medial, last])
    }

    /// `GetLastSoundOfAlias`: the last word of an alias without symbols, reduced to its vowel unless it
    /// already is a final sound.
    pub fn last_sound_of_alias(&self, alias: &str) -> String {
        let last_word = alias.rsplit(' ').next().unwrap_or_default();
        let mut last_sound: String = last_word.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
        if !self.finals.contains(&last_sound.as_str()) {
            for initial in self.initials.iter().filter(|i| !i.is_empty()) {
                last_sound = last_sound.replace(initial, "");
            }
        }
        last_sound
    }

    /// The IMF of a note, from its phonetic hint, its single syllable lyric or its romaji syllable;
    /// `None` when the lyric is none of these.
    pub fn note_imf(&self, note: &Note, is_romaji: bool, romaji_syllable: Option<&str>) -> anyhow::Result<Option<[String; 3]>> {
        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            return self.get_imf_from_hint(hint).map(Some);
        }
        if is_single_syllable(&note.lyric)? {
            return self.get_imf(&note.lyric).map(Some);
        }
        match romaji_syllable {
            Some(syllable) if is_romaji => self.get_imf(syllable).map(Some),
            _ => Ok(None),
        }
    }
}

pub(super) fn first_char(s: &str) -> anyhow::Result<char> {
    s.chars().next().ok_or_else(index_error)
}

pub(super) fn without_first_char(s: &str) -> String {
    s.chars().skip(1).collect()
}

fn is_single_syllable(lyric: &str) -> anyhow::Result<bool> {
    let first = lyric.encode_utf16().next().ok_or_else(index_error)?;
    Ok(lyric.encode_utf16().count() == 1 && (SYLLABLE_START..=SYLLABLE_END).contains(&first))
}

/// Singer lookups; C# only touches the singer on some paths, so a missing singer fails there.
pub(super) struct Otos<'a> {
    pub singer: Option<&'a SingerRef>,
}

impl Otos<'_> {
    pub fn find_oto(&self, alias: &str, tone: i32, color: &str) -> anyhow::Result<Option<Arc<UOto>>> {
        let singer = self.singer.ok_or_else(null_reference_error)?;
        Ok(mapped_oto(singer, alias, tone, color))
    }

    pub fn find(&self, alias: &str, tone: i32, color: &str) -> anyhow::Result<Option<String>> {
        Ok(self.find_oto(alias, tone, color)?.map(|oto| oto.alias.clone()))
    }

    pub fn exists(&self, alias: &str, tone: i32, color: &str) -> anyhow::Result<bool> {
        Ok(self.find(alias, tone, color)?.is_some())
    }

    /// The mapped alias of `phoneme + alt`, else of `phoneme`, else `phoneme`.
    pub fn map(&self, phoneme: &str, alt: &str, tone: i32, color: &str) -> anyhow::Result<String> {
        if let Some(alias) = self.find(&format!("{phoneme}{alt}"), tone, color)? {
            return Ok(alias);
        }
        Ok(self.find(phoneme, tone, color)?.unwrap_or_else(|| phoneme.to_string()))
    }

    /// `x` when `"x {phoneme}"` exists, otherwise `X`.
    fn connect(&self, sound: &str, phoneme: &str, tone: i32, color: &str) -> anyhow::Result<String> {
        if self.exists(&format!("{sound} {phoneme}"), tone, color)? {
            Ok(sound.to_string())
        } else {
            Ok(to_upper_invariant(sound))
        }
    }
}

fn single(phoneme: String) -> PhonemizerResult {
    PhonemizerResult::simple(phoneme)
}

fn process_vcv(
    singer: Option<&SingerRef>,
    input: &mut KoreanInput,
    ctx: &PhonemizerContext,
) -> anyhow::Result<PhonemizerResult> {
    let otos = Otos { singer };
    let total_duration = input.total_duration();
    let attr = attr_at(input.note(), 0);
    let color = attr.voice_color.unwrap_or_else(|| ctx.parent_voice_color());
    let shift = attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
    let alt = alt_suffix(attr.alternate.or_else(|| ctx.parent_alternate()));
    let attr1 = attr_at(input.note(), 1);
    let color1 = attr1.voice_color.unwrap_or_else(|| ctx.parent_voice_color());
    let shift1 = attr1.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
    let alt1 = alt_suffix(attr1.alternate.or_else(|| ctx.parent_alternate()));

    let prev_neighbour = input.prev_neighbour.as_deref();
    let converted = convert_romaji_note_to_hangeul(&input.notes, prev_neighbour, input.next_neighbour.as_deref())?;
    let notes = match converted {
        Some(conversion) => {
            input.converted_lyric = Some(conversion.notes[0].lyric.clone());
            conversion.notes
        }
        None => input.notes.to_vec(),
    };
    let note = &notes[0];
    let tone = note.tone;

    let current_is_romaji = is_korean_romaji(Some(&note.lyric))?;
    let prev_is_romaji = is_korean_romaji(prev_neighbour.map(|n| n.lyric.as_str()))?;
    let current_romaji_syllable = try_parse_korean_romaji(Some(&note.lyric));
    let prev_romaji_syllable = try_parse_korean_romaji(prev_neighbour.map(|n| n.lyric.as_str()));

    if END_LYRICS.contains(&note.lyric.as_str()) {
        let end = note.lyric.as_str();
        let Some(prev) = prev_neighbour else {
            return Ok(single(end.to_string()));
        };
        let phoneme = if otos.exists(&prev.lyric, tone, &color)? {
            let last_sound = VCV_TABLES.last_sound_of_alias(&prev.lyric);
            format!("{} {end}", otos.connect(&last_sound, end, tone, &color)?)
        } else {
            let Some(prev_imf) = VCV_TABLES.note_imf(prev, prev_is_romaji, prev_romaji_syllable.as_deref())? else {
                return Ok(single(end.to_string()));
            };
            let [_, medial, last] = &prev_imf;
            if last.is_empty() {
                let vowel = match first_char(medial)? {
                    'w' | 'y' => without_first_char(medial),
                    _ if medial == "oi" => without_first_char(medial),
                    _ if medial == "eui" || medial == "ui" => "i".to_string(),
                    _ => medial.clone(),
                };
                format!("{vowel} {end}")
            } else {
                format!("{} {end}", otos.connect(last, end, tone, &color)?)
            }
        };
        return Ok(single(otos.map(&phoneme, &alt, tone + shift, &color)?));
    }

    let Some([initial, mut medial, last]) =
        VCV_TABLES.note_imf(note, current_is_romaji, current_romaji_syllable.as_deref())?
    else {
        return Ok(single(note.lyric.clone()));
    };

    let mut phoneme = format!("{initial}{medial}");
    if matches!(initial.as_str(), "gg" | "dd" | "bb") && !otos.exists(&format!("- {initial}{medial}"), tone + shift, &color)? {
        phoneme = format!("{}{medial}", initial.replace('g', "k").replace('d', "t").replace('b', "p"));
    }
    if medial == "eui" && !otos.exists("- eui", tone + shift, &color)? {
        phoneme = format!("{initial}ui");
    }

    let prev_is_alias = match prev_neighbour {
        Some(prev) if prev.lyric != "bre" => otos.exists(&prev.lyric, tone + shift, &color)?,
        _ => false,
    };
    match prev_neighbour {
        Some(prev) if prev_is_alias => phoneme = format!("{} {phoneme}", VCV_TABLES.last_sound_of_alias(&prev.lyric)),
        Some(prev) if !END_LYRICS.contains(&prev.lyric.as_str()) => {
            let Some(prev_imf) = VCV_TABLES.note_imf(prev, prev_is_romaji, prev_romaji_syllable.as_deref())? else {
                return Ok(single(note.lyric.clone()));
            };
            let [_, prev_medial, prev_last] = &prev_imf;
            let prev_connect = if !prev_last.is_empty() {
                if SONORANTS.contains(&prev_last.as_str()) {
                    otos.connect(prev_last, &phoneme, tone + shift, &color)?
                } else {
                    "-".to_string()
                }
            } else {
                match first_char(prev_medial)? {
                    'w' | 'y' => without_first_char(prev_medial),
                    _ if prev_medial == "oe" => without_first_char(prev_medial),
                    _ if prev_medial == "eui" => "i".to_string(),
                    _ => prev_medial.clone(),
                }
            };
            phoneme = format!("{prev_connect} {phoneme}");
        }
        _ => phoneme = format!("- {phoneme}"),
    }

    if last.is_empty() {
        return Ok(single(otos.map(&phoneme, &alt, tone + shift, &color)?));
    }

    if medial == "eui" {
        medial = "ui".to_string();
    }
    let vowel = match first_char(&medial)? {
        'w' | 'y' => without_first_char(&medial),
        _ if medial == "oe" || medial == "ui" => without_first_char(&medial),
        _ => medial.clone(),
    };
    let tail = if otos.exists(&format!("{vowel} {last}"), tone + shift1, &color1)? {
        last.clone()
    } else {
        to_upper_invariant(&last)
    };
    let second = format!("{vowel} {tail}");

    let end_margin = if input.next_neighbour.is_none() { 120 } else { 180 };
    let second_position = (total_duration - end_margin).max(total_duration / 2);
    let first = otos.map(&phoneme, &alt, tone + shift, &color)?;
    let second = otos.map(&second, &alt1, tone + shift1, &color1)?;
    Ok(PhonemizerResult { phonemes: vec![Phoneme::new(first, 0), Phoneme::new(second, second_position)] })
}

#[derive(Default)]
pub struct KoreanVcv {
    singer: Option<SingerRef>,
}

pub type KoreanVcvPhonemizer = KoreanPhonemizer<KoreanVcv>;

impl KoreanProcess for KoreanVcv {
    const ROMANIZES_LYRICS: bool = true;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        self.singer = singer;
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        process_vcv(self.singer.as_ref(), input, ctx)
    }
}
