//! `KOtoJAPhonemizer`: Korean lyrics sung with Japanese voicebanks, through hiragana aliases.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Phoneme, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use super::korean_vcv::{first_char, without_first_char, ImfTables, Otos};
use crate::base::korean::{
    convert_romaji_note_to_hangeul, is_korean_romaji, try_parse_korean_romaji, KoreanInput, KoreanPhonemizer,
    KoreanProcess,
};
use crate::base::{alt_suffix, attr_at};
use crate::util::round_to_i32;
use crate::wanakana;

const INITIALS: [&str; 19] = ["g", "k", "n", "d", "t", "r", "m", "b", "p", "s", "s", "", "j", "ch", "ch", "k", "t", "p", "h"];
const MEDIALS: [&str; 21] =
    ["a", "e", "ya", "ye", "o", "e", "yo", "ye", "o", "wa", "we", "we", "yo", "u", "wo", "we", "wi", "yu", "u", "wi", "i"];
/// Final sounds in Unicode order, followed by the end breaths H, B and bre.
const FINALS: [&str; 31] = [
    "", "k", "k", "k", "n", "n", "n", "t", "r", "r", "r", "r", "r", "r", "r", "r", "m", "p", "p", "t", "t", "n", "t", "t", "k",
    "t", "p", "t", "", "", "",
];
const SONORANTS: [&str; 1] = ["n"];
const EXTRAS: [&str; 5] = ["f", "v", "z", "ts", "sh"];
const END_LYRICS: [&str; 7] = ["R", "-", "H", "B", "bre", "息", "吸"];

const TABLES: ImfTables =
    ImfTables { initials: &INITIALS, medials: &MEDIALS, finals: &FINALS, extras: &EXTRAS, normalizes_hint: false };

const CONSONANTS: [&str; 30] = [
    "ch=ち,ちぇ,ちゃ,ちゅ,ちょ",
    "gy=ぎ,ぎぇ,ぎゃ,ぎゅ,ぎょ",
    "ts=つ,つぁ,つぃ,つぇ,つぉ",
    "ty=てぃ,てぇ,てゃ,てゅ,てょ",
    "py=ぴ,ぴぇ,ぴゃ,ぴゅ,ぴょ",
    "ry=り,りぇ,りゃ,りゅ,りょ",
    "ny=に,にぇ,にゃ,にゅ,にょ",
    "r=ら,る,るぁ,るぃ,るぇ,るぉ,れ,ろ",
    "hy=ひ,ひぇ,ひゃ,ひゅ,ひょ",
    "dy=でぃ,でぇ,でゃ,でゅ,でょ",
    "by=び,びぇ,びゃ,びゅ,びょ",
    "b=ば,ぶ,ぶぁ,ぶぃ,ぶぇ,ぶぉ,べ,ぼ",
    "d=だ,で,ど,どぅ",
    "g=が,ぐ,ぐぁ,ぐぃ,ぐぇ,ぐぉ,げ,ご",
    "f=ふ,ふぁ,ふぃ,ふぇ,ふぉ,ふぃぇ,ふゃ,ふゅ,ふょ",
    "h=は,へ,ほ",
    "k=か,く,くぁ,くぃ,くぇ,くぉ,け,こ",
    "j=じ,じぇ,じゃ,じゅ,じょ",
    "m=ま,む,むぁ,むぃ,むぇ,むぉ,め,も",
    "n=な,ぬ,ぬぁ,ぬぃ,ぬぇ,ぬぉ,ね,の",
    "p=ぱ,ぷ,ぷぁ,ぷぃ,ぷぇ,ぷぉ,ぺ,ぽ",
    "s=さ,す,すぁ,すぃ,すぇ,すぉ,せ,そ",
    "sh=し,しぇ,しゃ,しゅ,しょ",
    "t=た,て,と,とぅ",
    "v=ヴ,ヴぁ,ヴぃ,ヴぇ,ヴぉ,ヴぃぇ,ヴゃ,ヴゅ,ヴょ",
    "ky=き,きぇ,きゃ,きゅ,きょ",
    "w=うぃ,うぇ,うぉ,わ,を",
    "y=いぇ,や,ゆ,よ",
    "z=ざ,ず,ずぁ,ずぃ,ずぇ,ずぉ,ぜ,ぞ",
    "my=み,みぇ,みゃ,みゅ,みょ",
];

const ALT_CV: &[(&str, &str)] = &[
    ("wo", "ulo"),
    ("kwi", "kuli"),
    ("kwe", "kule"),
    ("kwo", "kulo"),
    ("twa", "ta"),
    ("twi", "teli"),
    ("twe", "te"),
    ("two", "to"),
    ("nwa", "nula"),
    ("nwi", "nuli"),
    ("nwe", "nule"),
    ("nwo", "nulo"),
    ("hwa", "fa"),
    ("hwi", "fi"),
    ("hwe", "fe"),
    ("hwo", "fo"),
    ("mwa", "mula"),
    ("mwi", "muli"),
    ("mwe", "mule"),
    ("mwo", "mulo"),
    ("rwa", "rula"),
    ("rwi", "ruli"),
    ("rwe", "rule"),
    ("rwo", "rulo"),
    ("zwa", "zula"),
    ("zwi", "zuli"),
    ("zwe", "zule"),
    ("zwo", "zulo"),
    ("dwa", "da"),
    ("dwi", "deli"),
    ("dwe", "de"),
    ("dwo", "do"),
    ("bwa", "bula"),
    ("bwi", "buli"),
    ("bwe", "bule"),
    ("bwo", "bulo"),
    ("pwa", "pula"),
    ("pwi", "puli"),
    ("pwe", "pule"),
    ("pwo", "pulo"),
    ("chwa", "tsa"),
    ("chwi", "tsi"),
    ("chwe", "tse"),
    ("chwo", "tso"),
    ("jwa", "zula"),
    ("jwi", "zuli"),
    ("jwe", "zule"),
    ("jwo", "zulo"),
    ("ti", "teli"),
    ("tye", "tele"),
    ("tya", "telya"),
    ("tyu", "telyu"),
    ("tyo", "telyo"),
    ("tu", "tolu"),
    ("di", "deli"),
    ("dye", "dele"),
    ("dya", "delya"),
    ("dyu", "delyu"),
    ("dyo", "delyo"),
    ("du", "dolu"),
    ("zi", "zuli"),
    ("zye", "zulile"),
    ("zya", "zulya"),
    ("zyu", "zulyu"),
    ("zyo", "zulyo"),
    ("chye", "che"),
    ("chya", "cha"),
    ("chyu", "chu"),
    ("chyo", "cho"),
    ("fye", "file"),
    ("vye", "vile"),
    ("shye", "she"),
    ("shya", "sha"),
    ("shyu", "shu"),
    ("shyo", "sho"),
    ("shwa", "sha"),
    ("shwi", "shi"),
    ("shwe", "she"),
    ("shwo", "sho"),
    ("fwa", "fa"),
    ("fwi", "fi"),
    ("fwe", "fe"),
    ("fwo", "fo"),
    ("vwa", "va"),
    ("vwi", "vi"),
    ("vwe", "ve"),
    ("vwo", "vo"),
    ("tswa", "tsa"),
    ("tswi", "tsi"),
    ("tswe", "tse"),
    ("tswo", "tso"),
    ("tsye", "tse"),
    ("tsya", "tsa"),
    ("tsyu", "tsu"),
    ("tsyo", "tso"),
];

/// Spellings to fall back to when the voicebank lacks the plain or alternate one.
const CONDITIONAL_ALT: &[(&str, &str)] = &[
    ("ulo", "wo"),
    ("kwa", "ka"),
    ("kwi", "ki"),
    ("kwe", "ke"),
    ("kwo", "ko"),
    ("swa", "sa"),
    ("swi", "si"),
    ("swe", "se"),
    ("swo", "so"),
    ("nwa", "na"),
    ("nwi", "ni"),
    ("nwe", "ne"),
    ("nwo", "no"),
    ("fa", "ha"),
    ("fi", "hi"),
    ("fe", "he"),
    ("fo", "ho"),
    ("mwa", "ma"),
    ("mwi", "mi"),
    ("mwe", "me"),
    ("mwo", "mo"),
    ("rwa", "ra"),
    ("rwi", "ri"),
    ("rwe", "re"),
    ("rwo", "ro"),
    ("gwa", "ga"),
    ("gwi", "gi"),
    ("gwe", "ge"),
    ("gwo", "go"),
    ("zwa", "za"),
    ("zwi", "ji"),
    ("zwe", "ze"),
    ("zwo", "zo"),
    ("jwa", "ja"),
    ("jwi", "ji"),
    ("jwe", "je"),
    ("jwo", "jo"),
    ("chwa", "cha"),
    ("chwi", "chi"),
    ("chwe", "che"),
    ("chwo", "cho"),
    ("bwa", "ba"),
    ("bwi", "bi"),
    ("bwe", "be"),
    ("bwo", "bo"),
    ("pwa", "pa"),
    ("pwi", "pi"),
    ("pwe", "pe"),
    ("pwo", "po"),
    ("ye", "e"),
    ("kye", "ke"),
    ("sye", "se"),
    ("che", "te"),
    ("nye", "ne"),
    ("hye", "he"),
    ("mye", "me"),
    ("rye", "re"),
    ("gye", "ge"),
    ("je", "ze"),
    ("bye", "be"),
    ("pye", "pe"),
    ("tye", "te"),
    ("ti", "chi"),
    ("tya", "cha"),
    ("tyu", "chu"),
    ("tyo", "cho"),
    ("tu", "tsu"),
    ("tsa", "cha"),
    ("tsi", "chi"),
    ("tse", "che"),
    ("tso", "cho"),
    ("di", "ji"),
    ("dye", "de"),
    ("dya", "ja"),
    ("dyu", "ju"),
    ("dyo", "jo"),
    ("du", "zu"),
    ("zye", "je"),
    ("zya", "ja"),
    ("zyu", "ju"),
    ("zyo", "jo"),
    ("fye", "pye"),
    ("fya", "pya"),
    ("fyu", "pyu"),
    ("fyo", "pyo"),
    ("va", "ba"),
    ("vi", "bi"),
    ("vu", "bu"),
    ("ヴ", "ぶ"),
    ("ve", "be"),
    ("vo", "bo"),
    ("vye", "bye"),
    ("vya", "bya"),
    ("vyu", "byu"),
    ("vyo", "byo"),
    ("chye", "se"),
    ("jye", "ze"),
    ("we", "e"),
    ("wi", "i"),
    ("k", "ku"),
    ("t", "to"),
    ("p", "pu"),
    ("r", "ru"),
    ("m", "mu"),
];

static CONSONANT_LOOKUP: Lazy<HashMap<&str, &str>> = Lazy::new(|| {
    CONSONANTS
        .iter()
        .flat_map(|line| {
            let (consonant, kana) = line.split_once('=').expect("static table");
            kana.split(',').map(move |kana| (kana, consonant))
        })
        .collect()
});

fn to_hiragana(romaji: &str) -> String {
    wanakana::to_hiragana(romaji).replace('ゔ', "ヴ")
}

fn replaced<'a>(table: &[(&str, &'a str)], spelling: &'a str) -> &'a str {
    table.iter().find(|(from, _)| *from == spelling).map_or(spelling, |(_, to)| to)
}

fn alt_cv(spelling: &str) -> String {
    to_hiragana(replaced(ALT_CV, spelling))
}

fn conditional_alt(spelling: &str) -> String {
    to_hiragana(replaced(CONDITIONAL_ALT, spelling))
}

fn consonant_of_first_char(kana: &str) -> Option<&'static str> {
    let first = kana.chars().next().map_or_else(|| "\0".to_string(), |c| c.to_string());
    CONSONANT_LOOKUP.get(first.as_str()).copied()
}

fn consonant_of_first_two_units(kana: &str) -> Option<&'static str> {
    let units: Vec<u16> = kana.encode_utf16().take(2).collect();
    if units.len() < 2 {
        return None;
    }
    CONSONANT_LOOKUP.get(String::from_utf16_lossy(&units).as_str()).copied()
}

/// The consonant of a CV for its VC. A two-character match of the conditional spelling counts as
/// none, because C# stores it in a different variable than the one it reads.
fn vc_consonant(alt_kana: &str, conditional_kana: &str) -> &'static str {
    consonant_of_first_char(alt_kana)
        .or_else(|| consonant_of_first_two_units(alt_kana))
        .or_else(|| consonant_of_first_char(conditional_kana))
        .unwrap_or("")
}

fn without_semivowel(medial: &str) -> anyhow::Result<String> {
    Ok(match first_char(medial)? {
        'w' | 'y' => without_first_char(medial),
        _ => medial.to_string(),
    })
}

fn first_existing(otos: &Otos, candidates: &[String], tone: i32, color: &str) -> anyhow::Result<Option<String>> {
    for candidate in candidates {
        if otos.exists(candidate, tone, color)? {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

/// The alias for a final consonant after `vowel`: `"a n"`, `"* n"` or `n` in hiragana for ん, and the
/// romaji, alternate or conditional spelling for the others.
fn batchim_alias(otos: &Otos, vowel: &str, last: &str, tone: i32, color: &str) -> anyhow::Result<String> {
    if last == "n" {
        let n = to_hiragana(last);
        let candidates = [format!("{vowel} {n}"), format!("* {n}")];
        return Ok(first_existing(otos, &candidates, tone, color)?.unwrap_or(n));
    }
    let alt = alt_cv(last);
    let conditional = conditional_alt(last);
    let candidates = [format!("{vowel} {last}"), format!("{vowel} {alt}"), alt.clone(), format!("{vowel} {conditional}")];
    Ok(first_existing(otos, &candidates, tone, color)?.unwrap_or(conditional))
}

struct Attribute {
    color: String,
    shift: i32,
    alt: String,
}

fn attribute(input: &KoreanInput, index: i32, ctx: &PhonemizerContext) -> Attribute {
    let attr = attr_at(input.note(), index);
    Attribute {
        color: attr.voice_color.unwrap_or_else(|| ctx.parent_voice_color()),
        shift: attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift()),
        alt: alt_suffix(attr.alternate.or_else(|| ctx.parent_alternate())),
    }
}

fn single(phoneme: String) -> PhonemizerResult {
    PhonemizerResult::simple(phoneme)
}

fn process_ko_to_ja(
    singer: Option<&SingerRef>,
    input: &mut KoreanInput,
    ctx: &PhonemizerContext,
) -> anyhow::Result<PhonemizerResult> {
    let otos = Otos { singer };
    let Attribute { color, shift, alt } = attribute(input, 0, ctx);
    let Attribute { color: color1, shift: shift1, alt: alt1 } = attribute(input, 1, ctx);
    let Attribute { color: color2, shift: shift2, alt: alt2 } = attribute(input, 2, ctx);
    let consonant_stretch_ratio =
        attr_at(input.note(), 1).consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());

    let prev_neighbour = input.prev_neighbour.as_deref();
    let has_next_neighbour = input.next_neighbour.is_some();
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
        let mut phoneme = end.to_string();
        if otos.exists(&prev.lyric, tone + shift, &color)? {
            let candidate = format!("{} {end}", TABLES.last_sound_of_alias(&prev.lyric));
            if otos.exists(&candidate, tone + shift, &color)? {
                phoneme = candidate;
            }
        } else {
            let Some([_, medial, last]) = TABLES.note_imf(prev, prev_is_romaji, prev_romaji_syllable.as_deref())? else {
                return Ok(single(end.to_string()));
            };
            if last.is_empty() {
                // C# assigns inside the lookup condition, so the vowel stays whether or not the alias exists.
                phoneme = format!("{} {end}", without_semivowel(&medial)?);
            } else if last == "n" {
                let candidate = format!("n {end}");
                if otos.exists(&candidate, tone + shift, &color)? {
                    phoneme = candidate;
                }
            }
        }
        return Ok(single(otos.map(&phoneme, &alt, tone + shift, &color)?));
    }

    let Some([initial, medial, last]) =
        TABLES.note_imf(note, current_is_romaji, current_romaji_syllable.as_deref())?
    else {
        return Ok(single(note.lyric.clone()));
    };
    let spelling = format!("{initial}{medial}");
    let alt_kana = alt_cv(&spelling);
    let conditional_kana = conditional_alt(&spelling);

    let prev_is_alias = match prev_neighbour {
        Some(prev) if prev.lyric != "bre" => otos.exists(&prev.lyric, tone + shift, &color)?,
        _ => false,
    };
    let mut phoneme = match prev_neighbour {
        Some(prev) if prev_is_alias => {
            let last_sound = TABLES.last_sound_of_alias(&prev.lyric);
            let candidates = [
                format!("{last_sound} {alt_kana}"),
                format!("* {alt_kana}"),
                format!("- {alt_kana}"),
                alt_kana.clone(),
                format!("{last_sound} {conditional_kana}"),
                format!("* {conditional_kana}"),
                format!("- {conditional_kana}"),
            ];
            first_existing(&otos, &candidates, tone + shift, &color)?.unwrap_or(conditional_kana)
        }
        Some(prev) if !END_LYRICS.contains(&prev.lyric.as_str()) => {
            let Some([_, prev_medial, prev_last]) =
                TABLES.note_imf(prev, prev_is_romaji, prev_romaji_syllable.as_deref())?
            else {
                return Ok(single(note.lyric.clone()));
            };
            let prev_vowel = without_semivowel(&prev_medial)?;
            let exists = |alias: &str| otos.exists(alias, tone + shift, &color);
            let prev_connect = if prev_last.is_empty() {
                Some(prev_vowel.clone())
            } else if SONORANTS.contains(&prev_last.as_str()) {
                let connects = exists(&format!("{prev_last} {alt_kana}"))?
                    || exists(&format!("{prev_last} {conditional_kana}"))?;
                connects.then(|| prev_last.clone())
            } else {
                let prev_batchim = batchim_alias(&otos, &prev_vowel, &prev_last, prev.tone + shift, &color)?;
                if ["く", "る", "む", "ぷ"].iter().any(|kana| prev_batchim.contains(kana)) {
                    Some("u".to_string())
                } else if prev_batchim.contains('と') {
                    Some("o".to_string())
                } else if exists(&alt_kana)? || exists(&conditional_kana)? {
                    Some(String::new())
                } else if exists(&format!("- {alt_kana}"))? || exists(&format!("- {conditional_kana}"))? {
                    Some("-".to_string())
                } else {
                    None
                }
            };
            let connect = prev_connect.as_deref().unwrap_or("");
            let candidates = [
                format!("{connect} {alt_kana}"),
                format!("* {alt_kana}"),
                alt_kana.clone(),
                format!("{connect} {conditional_kana}"),
                format!("* {conditional_kana}"),
            ];
            let mut phoneme = first_existing(&otos, &candidates, tone + shift, &color)?.unwrap_or(conditional_kana);

            // C# looks the chosen alias up again through the alternate tables, so a prefixed alias like
            // "a か" rarely gets a VC here.
            let phoneme_alt = alt_cv(&phoneme);
            let phoneme_conditional = conditional_alt(&phoneme);
            let takes_vc = (prev_last.is_empty() || prev_last == "n")
                && (otos.exists(&phoneme_alt, tone + shift1, &color1)?
                    || otos.exists(&phoneme_conditional, tone + shift1, &color1)?);
            if takes_vc {
                let last_note = &notes[notes.len() - 1];
                let end_tick = last_note.position + last_note.duration;
                let cv_oto = match otos.find_oto(&phoneme_alt, tone + shift1, &color1)? {
                    Some(oto) => Some(oto),
                    None => otos.find_oto(&phoneme_conditional, tone + shift1, &color1)?,
                };
                let vc_ticks = cv_oto.map_or(60, |oto| {
                    let lead_ms = if oto.overlap < 0.0 { oto.preutter - oto.overlap } else { oto.preutter };
                    -ctx.time_axis.ms_to_tick_at(-lead_ms, end_tick)
                });
                let vc_length =
                    round_to_i32(f64::min(f64::from(prev.duration / 2), f64::from(vc_ticks) * consonant_stretch_ratio));

                let vc_connect = if prev_last.is_empty() { prev_vowel } else { prev_last.clone() };
                let consonant = vc_consonant(&phoneme_alt, &phoneme_conditional);
                let mut vc = format!("{vc_connect} {consonant}");
                phoneme = otos.map(&phoneme, &alt1, tone + shift1, &color1)?;
                let vc_at = |vc: String| Phoneme::new(vc, -vc_length);

                if !last.is_empty() {
                    let second = batchim_alias(&otos, &without_semivowel(&medial)?, &last, tone + shift, &color)?;
                    let total_duration = input.total_duration();
                    let end_margin = if has_next_neighbour { 180 } else { 120 };
                    let second_position = (total_duration - end_margin).max(total_duration / 2);
                    phoneme = otos.map(&phoneme, &alt1, tone + shift1, &color1)?;
                    vc = otos.map(&vc, "", prev.tone + shift, &color)?;
                    let second = otos.map(&second, &alt2, tone + shift2, &color2)?;
                    if exists(&vc)? && exists(&phoneme)? && exists(&second)? {
                        let phonemes =
                            vec![vc_at(vc), Phoneme::new(phoneme, 0), Phoneme::new(second, second_position)];
                        return Ok(PhonemizerResult { phonemes });
                    }
                }
                vc = otos.map(&vc, "", prev.tone + shift, &color)?;
                if exists(&vc)? && exists(&phoneme)? {
                    return Ok(PhonemizerResult { phonemes: vec![vc_at(vc), Phoneme::new(phoneme, 0)] });
                }
            }
            phoneme
        }
        _ => {
            let candidates = [format!("- {alt_kana}"), alt_kana.clone(), format!("- {conditional_kana}")];
            first_existing(&otos, &candidates, tone + shift, &color)?.unwrap_or(conditional_kana)
        }
    };

    if last.is_empty() {
        return Ok(single(otos.map(&phoneme, &alt, tone + shift, &color)?));
    }
    let second = batchim_alias(&otos, &without_semivowel(&medial)?, &last, tone + shift, &color)?;
    let total_duration = input.total_duration();
    let end_margin = if has_next_neighbour { 180 } else { 120 };
    let second_position = (total_duration - end_margin).max(total_duration / 2);
    phoneme = otos.map(&phoneme, &alt, tone + shift, &color)?;
    let second = otos.map(&second, &alt1, tone + shift1, &color1)?;
    Ok(PhonemizerResult { phonemes: vec![Phoneme::new(phoneme, 0), Phoneme::new(second, second_position)] })
}

#[derive(Default)]
pub struct KoToJa {
    singer: Option<SingerRef>,
}

pub type KoToJaPhonemizer = KoreanPhonemizer<KoToJa>;

impl KoreanProcess for KoToJa {
    const ROMANIZES_LYRICS: bool = true;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        self.singer = singer;
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        process_ko_to_ja(self.singer.as_ref(), input, ctx)
    }
}
