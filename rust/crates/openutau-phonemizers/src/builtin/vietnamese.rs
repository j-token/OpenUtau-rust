//! Lyric analysis and alias mapping shared by the Vietnamese CVVC, VCV and VINA phonemizers.
//!
//! The C# sources compare with culture-sensitive `StartsWith`/`EndsWith`; these ports compare ordinally,
//! which only differs for decomposed (NFD) input.

use std::collections::HashMap;

use openutau_core::api::{to_unicode_elements, Note, Phoneme, PhonemizerContext};
use openutau_core::ustx::SingerRef;

use crate::base::{alt_suffix, attr_at, mapped_oto};
use crate::util::to_lower_invariant;

/// `tail=lyric,lyric,...` lines mapping the last text element of a lyric to its tail sound.
pub(super) fn vowel_lookup(lines: &[&'static str]) -> HashMap<&'static str, &'static str> {
    lines
        .iter()
        .filter_map(|line| line.split_once('='))
        .flat_map(|(tail, lyrics)| lyrics.split(',').map(move |lyric| (lyric, tail)))
        .collect()
}

/// Sequential `string.Replace` calls.
pub(super) fn replace_seq(text: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(text.to_string(), |text, (from, to)| text.replace(from, to))
}

pub(super) fn ends_with_any(text: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suffix| text.ends_with(suffix))
}

pub(super) fn starts_with_any(text: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| text.starts_with(prefix))
}

pub(super) fn contains_any(text: &str, parts: &[&str]) -> bool {
    parts.iter().any(|part| text.contains(part))
}

pub(super) const VOWEL_SYMBOLS: [(&str, &str); 7] =
    [("ă", "a"), ("â", "A"), ("ơ", "@"), ("y", "i"), ("ê", "E"), ("ô", "O"), ("ư", "U")];
const INITIAL_SYMBOLS: [(&str, &str); 6] = [("C", "ch"), ("K", "kh"), ("N", "ng"), ("J", "nh"), ("Z", "tr"), ("T", "th")];
const FINAL_SYMBOLS: [(&str, &str); 3] = [("C", "ch"), ("N", "ng"), ("J", "nh")];
pub(super) const NASAL_SYMBOLS: [(&str, &str); 2] = [("N", "ng"), ("J", "nh")];

pub(super) fn vowels(text: &str) -> String {
    replace_seq(text, &VOWEL_SYMBOLS)
}

pub(super) fn initials(text: &str) -> String {
    replace_seq(text, &INITIAL_SYMBOLS)
}

pub(super) fn finals(text: &str) -> String {
    replace_seq(text, &FINAL_SYMBOLS)
}

pub(super) fn vowels_and_finals(text: &str) -> String {
    finals(&vowels(text))
}

pub(super) fn vowels_and_initials(text: &str) -> String {
    initials(&vowels(text))
}

pub(super) fn vowels_and_nasals(text: &str) -> String {
    replace_seq(&vowels(text), &NASAL_SYMBOLS)
}

/// Drops the tone mark of every lower-case vowel, keeping the vowel's own diacritic.
pub(super) fn fold_tone_marks(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' => 'a',
            'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' => 'ă',
            'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' => 'â',
            'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' => 'ơ',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' => 'e',
            'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'ê',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' => 'o',
            'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' => 'ô',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' => 'u',
            'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'ư',
            other => other,
        })
        .collect()
}

const GI_WORDS: [&str; 9] = ["gi", "gin", "gim", "ginh", "ging", "git", "gip", "gic", "gich"];
const GI_SYMBOLS: [(&str, &str); 5] = [("gi", "zi"), ("ng", "N"), ("nh", "J"), ("ch", "C"), ("c", "k")];

/// The spelling-to-symbol replacements of the current note; VINA writes "tr" as "C" instead of "Z".
pub(super) fn note_symbols(tr: &'static str) -> [(&'static str, &'static str); 17] {
    [
        ("ch", "C"),
        ("d", "z"),
        ("đ", "d"),
        ("ph", "f"),
        ("ch", "C"),
        ("gi", "z"),
        ("gh", "g"),
        ("c", "k"),
        ("kh", "K"),
        ("ng", "N"),
        ("ngh", "N"),
        ("nh", "J"),
        ("x", "s"),
        ("tr", tr),
        ("th", "T"),
        ("q", "k"),
        ("r", "z"),
    ]
}

/// The current note's lyric: `lyric` lower-cased and without tone marks (the C# `note.lyric`), and
/// `symbols` with every consonant spelled as one symbol character (the C# `loi`).
pub(super) struct CurrentLyric {
    pub lyric: String,
    pub symbols: String,
}

impl CurrentLyric {
    pub fn new(raw_lyric: &str, symbols: &[(&str, &str)]) -> Self {
        let keeps_case = raw_lyric.starts_with('?') || raw_lyric == "R";
        let lowered = if keeps_case { raw_lyric.to_string() } else { to_lower_invariant(raw_lyric) };
        let mut lyric = fold_tone_marks(&lowered);
        if lyric == "quôc" {
            lyric = "quâc".to_string();
        }
        let symbols = if GI_WORDS.contains(&lyric.as_str()) {
            replace_seq(&lyric, &GI_SYMBOLS)
        } else {
            replace_seq(&lyric, symbols)
        };
        CurrentLyric { lyric, symbols }
    }

    /// `loi.Length`.
    pub fn len(&self) -> usize {
        self.symbols.chars().count()
    }
}

/// Phoneme split positions in ticks, scaled down for notes shorter than 350 ticks.
pub(super) struct Timing {
    pub short: i32,
    pub long: i32,
    pub medium: i32,
    pub end: i32,
}

impl Timing {
    /// CVVC and VINA put the short split of a short note at 4/7 of it, VCV at 4/8.
    pub fn new(total_duration: i32, short_divisor: i32) -> Self {
        if total_duration < 350 {
            Timing {
                short: total_duration * 4 / short_divisor,
                long: total_duration / 6,
                medium: total_duration / 3,
                end: total_duration * 4 / 5,
            }
        } else {
            Timing { short: total_duration - 170, long: 90, medium: 180, end: total_duration - 50 }
        }
    }
}

/// `VCP`: how far before the note a VC transition starts.
pub(super) fn vc_position(prev_neighbour: Option<&Note>, symbols: &str) -> i32 {
    let prev_duration = prev_neighbour.map_or(0, |prev| prev.duration);
    if prev_duration < 160 && prev_neighbour.is_some() {
        return -(prev_duration * 4 / 8);
    }
    let soft_onsets = ["b", "d", "g", "d", "k", "l", "m", "n", "nh", "ng", "t", "th", "v", "w", "y"];
    if starts_with_any(symbols, &soft_onsets) {
        -70
    } else {
        -110
    }
}

/// The C# `PR`: the previous lyric lower-cased, without tone marks and with consonant symbols, where
/// "qu" becomes "w" instead of the current note's "k".
pub(super) fn previous_symbols(prev_lyric: &str, tr: &str) -> String {
    let mut lyric = if prev_lyric == "R" { prev_lyric.to_string() } else { to_lower_invariant(prev_lyric) };
    if lyric == "gi" {
        lyric = "zi".to_string();
    }
    let symbols = [
        ("ch", "C"),
        ("d", "z"),
        ("đ", "d"),
        ("ph", "f"),
        ("ch", "C"),
        ("gi", "z"),
        ("gh", "g"),
        ("c", "k"),
        ("kh", "K"),
        ("ng", "N"),
        ("ngh", "N"),
        ("nh", "J"),
        ("x", "s"),
        ("tr", tr),
        ("th", "T"),
        ("qu", "w"),
    ];
    replace_seq(&fold_tone_marks(&lyric), &symbols)
}

/// The previous lyric's tail sound from its last text element, or None when the lookup has no entry.
/// A "?"-prefixed previous lyric is taken as written: its last letters give the tail.
pub(super) fn previous_tail(prev: &Note, lookup: &HashMap<&'static str, &'static str>) -> Option<String> {
    let tail = lookup_tail(prev, lookup)?;
    let raw = prev.lyric.as_str();
    if !raw.starts_with('?') {
        return Some(tail.to_string());
    }
    let tail = if ends_with_any(raw, &["ch", "t", "k", "p"]) {
        "-".to_string()
    } else if raw.ends_with("ng") {
        "ng".to_string()
    } else if raw.ends_with("nh") {
        "nh".to_string()
    } else {
        raw.chars().last().map(String::from).unwrap_or_default()
    };
    Some(tail)
}

/// The lookup entry of the last text element of the previous phonetic hint, or else lyric.
pub(super) fn lookup_tail(prev: &Note, lookup: &HashMap<&'static str, &'static str>) -> Option<String> {
    let lyric = prev.phonetic_hint.as_deref().unwrap_or(&prev.lyric);
    let elements = to_unicode_elements(lyric);
    lookup.get(elements.last().map(String::as_str).unwrap_or("")).map(|tail| tail.to_string())
}

pub(super) fn at(phoneme: impl Into<String>, position: i32) -> Phoneme {
    Phoneme::new(phoneme, position)
}

/// Maps each phoneme to a pitched alias. The first phoneme takes the previous note's pitch when it is
/// adjacent; the others take the pitch of the (extender) note they start in.
pub(super) fn map_to_pitched_aliases(
    phonemes: &mut [Phoneme],
    notes: &[Note],
    prevs: &[Note],
    singer: &SingerRef,
    ctx: &PhonemizerContext,
) {
    let note = &notes[0];
    let mut note_index = 0;
    for (i, phoneme) in phonemes.iter_mut().enumerate() {
        let attr = attr_at(note, i as i32);
        let alt = alt_suffix(attr.alternate.or_else(|| ctx.parent_alternate()));
        let color = attr.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        let tone_shift = attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        while note_index < notes.len() - 1 && notes[note_index].position - note.position < phoneme.position {
            note_index += 1;
        }
        let tone = match prevs.last() {
            Some(prev) if i == 0 => prev.tone,
            _ => notes[note_index].tone,
        };
        if let Some(oto) = mapped_oto(singer, &format!("{}{alt}", phoneme.phoneme), tone + tone_shift, &color) {
            phoneme.phoneme = oto.alias.clone();
        }
    }
}

#[cfg(test)]
pub(super) mod test_singer {
    use std::any::Any;
    use std::sync::Arc;

    use openutau_core::api::{Note, PhonemeAttributes, Phonemizer, PhonemizerContext};
    use openutau_core::ustx::{Singer, SingerRef, UOto, USingerType};

    /// `VietnamesePhonemizerTest.PitchSinger`: every alias exists and is named after the requested pitch.
    struct PitchSinger;

    impl Singer for PitchSinger {
        fn id(&self) -> String {
            "pitch".into()
        }
        fn name(&self) -> String {
            "pitch".into()
        }
        fn singer_type(&self) -> USingerType {
            USingerType::Classic
        }
        fn found(&self) -> bool {
            true
        }
        fn loaded(&self) -> bool {
            true
        }
        fn try_get_mapped_oto(&self, _phoneme: &str, tone: i32, _color: Option<&str>) -> Option<Arc<UOto>> {
            Some(Arc::new(UOto::dummy(&format!("pitch-{tone}"))))
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    fn pitch_singer() -> SingerRef {
        Arc::new(PitchSinger)
    }

    /// `LeadingPhonemeUsesResolvedPitch`: the first phoneme's alias with or without an adjacent previous note.
    pub fn leading_phoneme(phonemizer: &mut dyn Phonemizer, has_previous_note: bool) -> String {
        phonemizer.set_singer(Some(pitch_singer())).unwrap();
        let note = Note {
            lyric: "a".into(),
            tone: 72,
            position: 480,
            duration: 480,
            phoneme_attributes: vec![PhonemeAttributes { index: 0, tone_shift: Some(3), ..Default::default() }],
            ..Default::default()
        };
        let previous = Note { lyric: "a".into(), tone: 60, position: 0, duration: 480, ..Default::default() };
        let previous = has_previous_note.then_some(&previous);
        let prevs: Vec<Note> = previous.into_iter().cloned().collect();

        let result = phonemizer
            .process(&[note], previous, None, previous, None, &prevs, &PhonemizerContext::default())
            .unwrap();

        result.phonemes.first().expect("phonemes").phoneme.clone()
    }

    /// `EndingPhonemeUsesExtendedNotePitch`: the last phoneme's alias of a note with an extender.
    pub fn ending_phoneme(phonemizer: &mut dyn Phonemizer) -> String {
        phonemizer.set_singer(Some(pitch_singer())).unwrap();
        let note = Note { lyric: "a".into(), tone: 72, position: 0, duration: 480, ..Default::default() };
        let extension = Note { lyric: "+".into(), tone: 84, position: 480, duration: 480, ..Default::default() };

        let result =
            phonemizer.process(&[note, extension], None, None, None, None, &[], &PhonemizerContext::default()).unwrap();

        result.phonemes.last().expect("phonemes").phoneme.clone()
    }
}
