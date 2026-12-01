//! `KoreanPhonemizerUtil` (Hangul decomposition and the standard pronunciation rules applied across
//! neighbouring syllables) and `BaseKoreanPhonemizer`.
//!
//! Jamo are kept as the C# strings: `" "` is a syllable without final consonant and `"null"` marks a
//! missing neighbour syllable.

use std::borrow::Cow;
use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use super::{alt_suffix, attr_at, mapped_oto};

/// Initial consonant, medial vowel and final consonant of one syllable.
pub type Syllable = [&'static str; 3];

pub const NULL_SYLLABLE: Syllable = ["null", "null", "null"];

const FIRST_CONSONANTS: [&str; 19] =
    ["ㄱ", "ㄲ", "ㄴ", "ㄷ", "ㄸ", "ㄹ", "ㅁ", "ㅂ", "ㅃ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅉ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ"];
const MIDDLE_VOWELS: [&str; 21] = [
    "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅘ", "ㅙ", "ㅚ", "ㅛ", "ㅜ", "ㅝ", "ㅞ", "ㅟ", "ㅠ", "ㅡ", "ㅢ", "ㅣ",
];
const LAST_CONSONANTS: [&str; 28] = [
    " ", "ㄱ", "ㄲ", "ㄳ", "ㄴ", "ㄵ", "ㄶ", "ㄷ", "ㄹ", "ㄺ", "ㄻ", "ㄼ", "ㄽ", "ㄾ", "ㄿ", "ㅀ", "ㅁ", "ㅂ", "ㅄ", "ㅅ", "ㅆ",
    "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
];

const HANGEUL_UNICODE_START: u32 = 0xAC00;
/// The C# bound, three code points short of 힣, so 힠..힣 are not treated as Hangul by `is_hangeul`.
const HANGEUL_UNICODE_END: u32 = 0xD79F;
const HANGEUL_SYLLABLE_COUNT: u32 = 19 * 21 * 28;

/// ㄱ ㄷ ㅂ ㅈ ㅅ in the order the aspirate and fortis tables use.
const BASIC_SOUNDS: [&str; 5] = ["ㄱ", "ㄷ", "ㅂ", "ㅈ", "ㅅ"];
const ASPIRATE_SOUNDS: [&str; 5] = ["ㅋ", "ㅌ", "ㅍ", "ㅊ", "ㅌ"];
const FORTIS_SOUNDS: [&str; 5] = ["ㄲ", "ㄸ", "ㅃ", "ㅉ", "ㅆ"];
const NASAL_SOUNDS: [&str; 3] = ["ㄴ", "ㅇ", "ㅁ"];

const ROMAJI_FIRST_CONSONANTS: [(&str, &str); 23] = [
    ("g", "ㄱ"),
    ("n", "ㄴ"),
    ("d", "ㄷ"),
    ("r", "ㄹ"),
    ("l", "ㄹ"),
    ("m", "ㅁ"),
    ("b", "ㅂ"),
    ("s", "ㅅ"),
    ("j", "ㅈ"),
    ("ch", "ㅊ"),
    ("k", "ㅋ"),
    ("t", "ㅌ"),
    ("p", "ㅍ"),
    ("h", "ㅎ"),
    ("gg", "ㄲ"),
    ("kk", "ㄲ"),
    ("dd", "ㄸ"),
    ("tt", "ㄸ"),
    ("bb", "ㅃ"),
    ("pp", "ㅃ"),
    ("ss", "ㅆ"),
    ("jj", "ㅉ"),
    ("", "ㅇ"),
];
const ROMAJI_MIDDLE_VOWELS: [(&str, &str); 23] = [
    ("yae", "ㅒ"),
    ("yeo", "ㅕ"),
    ("wae", "ㅙ"),
    ("weo", "ㅝ"),
    ("eui", "ㅢ"),
    ("ui", "ㅢ"),
    ("wa", "ㅘ"),
    ("oe", "ㅚ"),
    ("wo", "ㅝ"),
    ("wi", "ㅟ"),
    ("we", "ㅞ"),
    ("ya", "ㅑ"),
    ("yu", "ㅠ"),
    ("ye", "ㅖ"),
    ("yo", "ㅛ"),
    ("ae", "ㅐ"),
    ("eu", "ㅡ"),
    ("eo", "ㅓ"),
    ("a", "ㅏ"),
    ("i", "ㅣ"),
    ("u", "ㅜ"),
    ("e", "ㅔ"),
    ("o", "ㅗ"),
];
const ROMAJI_LAST_CONSONANTS: [(&str, &str); 8] =
    [("k", "ㄱ"), ("n", "ㄴ"), ("t", "ㄷ"), ("l", "ㄹ"), ("m", "ㅁ"), ("p", "ㅂ"), ("ng", "ㅇ"), ("", " ")];

pub const PLAIN_VOWELS: [&str; 8] = ["ㅏ", "ㅣ", "ㅜ", "ㅔ", "ㅗ", "ㅡ", "ㅓ", "ㅢ"];
pub const HARD_BATCHIMS: [&str; 4] = ["ㄱ", "ㄷ", "ㅂ", "ㅁ"];

/// The `IndexOutOfRangeException` C# throws when indexing past a string or table.
pub fn index_error() -> anyhow::Error {
    anyhow::anyhow!("Index was outside the bounds of the array.")
}

/// The `NullReferenceException` C# throws on a missing singer, setting or lyric.
pub fn null_reference_error() -> anyhow::Error {
    anyhow::anyhow!("Object reference not set to an instance of an object.")
}

/// A C# `Dictionary` lookup over a table kept in the dictionary's order.
pub fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> anyhow::Result<T> {
    table
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
        .ok_or_else(|| anyhow::anyhow!("The given key '{key}' was not present in the dictionary."))
}

pub fn contains_key<T>(table: &[(&str, T)], key: &str) -> bool {
    table.iter().any(|(k, _)| *k == key)
}

/// `string.Substring(0, Length - 1)`, failing on an empty string like C#.
pub fn drop_last_char(s: &str) -> anyhow::Result<String> {
    let mut chars = s.chars();
    chars.next_back().ok_or_else(|| anyhow::anyhow!("Length cannot be less than zero."))?;
    Ok(chars.as_str().to_string())
}

fn basic_sound_index(jamo: &str) -> Option<usize> {
    BASIC_SOUNDS.iter().position(|s| *s == jamo)
}

pub fn is_nasal_sound(jamo: &str) -> bool {
    NASAL_SOUNDS.contains(&jamo)
}

fn is_hangeul_char(c: char) -> bool {
    (HANGEUL_UNICODE_START..=HANGEUL_UNICODE_END).contains(&(c as u32))
}

/// `KoreanPhonemizerUtil.IsHangeul`: checks the first character, ignoring leading `!`.
/// A lyric made only of `!` fails like the C# indexing does.
pub fn is_hangeul(character: Option<&str>) -> anyhow::Result<bool> {
    let Some(character) = character else {
        return Ok(false);
    };
    if character.starts_with('!') {
        let first = character.trim_start_matches('!').chars().next().ok_or_else(index_error)?;
        return Ok(is_hangeul_char(first));
    }
    Ok(character.chars().next().is_some_and(is_hangeul_char))
}

pub fn is_korean_romaji(lyric: Option<&str>) -> anyhow::Result<bool> {
    Ok(!is_hangeul(lyric)? && try_parse_korean_romaji(lyric).is_some())
}

/// `KoreanPhonemizerUtil.TryParseKoreanRomaji`: the Hangul syllable spelled by `romaji`, taking the first
/// match in the C# dictionaries' order.
pub fn try_parse_korean_romaji(romaji: Option<&str>) -> Option<String> {
    let romaji = romaji.filter(|r| !r.is_empty())?;
    for (first, first_jamo) in ROMAJI_FIRST_CONSONANTS {
        let Some(rest) = romaji.strip_prefix(first) else {
            continue;
        };
        for (middle, middle_jamo) in ROMAJI_MIDDLE_VOWELS {
            let Some(last) = rest.strip_prefix(middle) else {
                continue;
            };
            if let Some((_, last_jamo)) = ROMAJI_LAST_CONSONANTS.iter().find(|(l, _)| *l == last) {
                let result = merge([first_jamo, middle_jamo, last_jamo]);
                log::debug!("Korean Romaji Parsed: {romaji} -> {result}");
                return Some(result);
            }
        }
    }
    None
}

/// `KoreanPhonemizerUtil.Separate`: splits the first character into jamo. Characters outside the
/// Hangul syllable block fail like the C# table lookups do.
pub fn separate(character: &str) -> anyhow::Result<Syllable> {
    let code = character.chars().next().ok_or_else(index_error)? as u32;
    let index = code.checked_sub(HANGEUL_UNICODE_START).filter(|i| *i < HANGEUL_SYLLABLE_COUNT).ok_or_else(index_error)?;
    let last = index % 28;
    let middle = (index / 28) % 21;
    let first = index / 28 / 21;
    Ok([FIRST_CONSONANTS[first as usize], MIDDLE_VOWELS[middle as usize], LAST_CONSONANTS[last as usize]])
}

/// `KoreanPhonemizerUtil.Merge`: composes jamo into a syllable; a blank initial consonant counts as ㅇ.
pub fn merge(syllable: [&str; 3]) -> String {
    let first_char = |s: &str| s.chars().next().unwrap_or('\0');
    let index_of = |table: &[&str], c: char| table.iter().position(|j| first_char(j) == c).map_or(-1, |i| i as i64);
    let first = match first_char(syllable[0]) {
        ' ' => 'ㅇ',
        c => c,
    };
    let code = HANGEUL_UNICODE_START as i64
        + (index_of(&FIRST_CONSONANTS, first) * 21 + index_of(&MIDDLE_VOWELS, first_char(syllable[1]))) * 28
        + index_of(&LAST_CONSONANTS, first_char(syllable[2]));
    u32::try_from(code).ok().and_then(char::from_u32).unwrap_or(char::REPLACEMENT_CHARACTER).to_string()
}

/// `Variate(Hashtable separated)`: the final consonant of a word-final syllable.
pub fn variate_final(syllable: Syllable) -> Syllable {
    let last = match syllable[2] {
        "ㄽ" | "ㄾ" | "ㄼ" | "ㅀ" => "ㄹ",
        "ㄵ" | "ㅅ" | "ㅆ" | "ㅈ" | "ㅉ" | "ㅊ" => "ㄷ",
        "ㅃ" | "ㅍ" | "ㄿ" | "ㅄ" => "ㅂ",
        "ㄲ" | "ㅋ" | "ㄺ" | "ㄳ" => "ㄱ",
        "ㄻ" => "ㅁ",
        "ㄶ" => "ㄴ",
        other => other,
    };
    [syllable[0], syllable[1], last]
}

/// `Variate(Hashtable firstCharSeparated, Hashtable nextCharSeparated)`: applies the pronunciation rules
/// between a syllable and the next one.
pub fn variate_pair(first: Syllable, next: Syllable) -> (Syllable, Syllable) {
    let mut last = first[2];
    let mut initial = next[0];

    if last != " " && initial == "ㅎ" {
        match basic_sound_index(last) {
            Some(i) => {
                initial = ASPIRATE_SOUNDS[i];
                last = " ";
            }
            None => initial = "ㅇ",
        }
    }

    if initial == "ㅇ" && last != " " {
        let liaison = match last {
            "ㄳ" => Some(("ㄱ", "ㅅ")),
            "ㄵ" => Some(("ㄴ", "ㅈ")),
            "ㄶ" => Some(("ㄴ", "ㅎ")),
            "ㄺ" => Some(("ㄹ", "ㄱ")),
            "ㄼ" => Some(("ㄹ", "ㅂ")),
            "ㄽ" => Some(("ㄹ", "ㅅ")),
            "ㄾ" => Some(("ㄹ", "ㅌ")),
            "ㄿ" => Some(("ㄹ", "ㅍ")),
            "ㅀ" => Some(("ㄹ", "ㅎ")),
            "ㅄ" => Some(("ㅂ", "ㅅ")),
            "ㄻ" => Some(("ㄹ", "ㅁ")),
            "ㅇ" => None,
            _ => Some((" ", last)),
        };
        if let Some((new_last, new_initial)) = liaison {
            last = new_last;
            initial = new_initial;
        }
    }

    let aspirated_initial = (initial != "ㅅ").then(|| basic_sound_index(initial)).flatten();
    match (last, aspirated_initial) {
        ("ㅎ", Some(i)) => {
            last = " ";
            initial = ASPIRATE_SOUNDS[i];
        }
        ("ㅎ", None) if initial == "ㅇ" => last = " ",
        ("ㄶ", Some(i)) => {
            last = "ㄴ";
            initial = ASPIRATE_SOUNDS[i];
        }
        ("ㅀ", Some(i)) => {
            last = "ㄹ";
            initial = ASPIRATE_SOUNDS[i];
        }
        _ => {}
    }

    if matches!(last, "ㄳ" | "ㄵ" | "ㄽ" | "ㄾ" | "ㅄ" | "ㄼ" | "ㄺ" | "ㄿ") {
        if let Some(i) = basic_sound_index(initial) {
            initial = FORTIS_SOUNDS[i];
        }
    }

    last = match last {
        "ㄽ" | "ㄾ" | "ㄼ" => "ㄹ",
        "ㄵ" | "ㅅ" | "ㅆ" | "ㅈ" | "ㅉ" | "ㅊ" | "ㅌ" => "ㄷ",
        "ㅃ" | "ㅍ" | "ㄿ" | "ㅄ" => "ㅂ",
        "ㄲ" | "ㅋ" | "ㄺ" | "ㄳ" => "ㄱ",
        "ㄻ" => "ㅁ",
        other => other,
    };

    if basic_sound_index(last).is_some() {
        if let Some(i) = basic_sound_index(initial) {
            initial = FORTIS_SOUNDS[i];
        }
    }

    match basic_sound_index(last) {
        Some(i) if initial == "ㅎ" => {
            initial = ASPIRATE_SOUNDS[i];
            last = " ";
        }
        _ if initial == "ㅎ" => initial = "ㅇ",
        _ => {}
    }

    if last != " " && initial == "ㅇ" && last != "ㅇ" {
        initial = last;
        last = " ";
    }

    let nasalizes = initial != "ㅇ" && (is_nasal_sound(initial) || initial == "ㄹ");
    if nasalizes {
        last = match last {
            "ㄱ" => "ㅇ",
            "ㄷ" => "ㄴ",
            "ㅂ" => "ㅁ",
            other => other,
        };
    }

    if last == "ㄴ" && initial == "ㄹ" {
        last = "ㄹ";
    } else if last == "ㄹ" && initial == "ㄴ" {
        initial = "ㄹ";
    }

    if last == "ㄴ" && initial == "ㄱ" {
        last = "ㅇ";
    }

    ([first[0], first[1], last], [initial, next[1], next[2]])
}

fn separate_final(character: &str) -> anyhow::Result<Syllable> {
    Ok(variate_final(separate(character)?))
}

/// Where a lyric ending with `.` marks the end of a word.
#[derive(Clone, Copy, PartialEq)]
enum WordEnd {
    Prev,
    Current,
}

/// `KoreanPhonemizerUtil.Variate(Note? prevNeighbour, Note note, Note? nextNeighbour)` on the lyrics:
/// the previous, current and next syllables after the pronunciation rules, `NULL_SYLLABLE` where a
/// neighbour is missing. `!` turns the rules off for a note and a trailing `.` ends a word.
pub fn variate(prev: Option<&str>, current: &str, next: Option<&str>) -> anyhow::Result<[Syllable; 3]> {
    let mut prev = prev;
    let mut current = current;
    let mut next = next;

    if !is_hangeul(prev)? {
        prev = None;
    } else if !is_hangeul(next)? {
        next = None;
    }
    if prev.is_some_and(|l| l.starts_with('!')) {
        prev = None;
    }
    if current.starts_with('!') {
        current = current.trim_start_matches('!');
        prev = None;
        next = None;
    }
    if next.is_some_and(|l| l.starts_with('!')) {
        next = None;
    }

    let mut word_end = None;
    if let Some(lyric) = prev.filter(|l| l.ends_with('.')) {
        prev = Some(lyric.trim_end_matches('.'));
        word_end = Some(WordEnd::Prev);
    }
    if current.ends_with('.') {
        current = current.trim_end_matches('.');
        word_end = Some(WordEnd::Current);
    }
    if let Some(lyric) = next.filter(|l| l.ends_with('.')) {
        next = Some(lyric.trim_end_matches('.'));
    }

    match (prev, next) {
        (None, Some(next)) => {
            if word_end == Some(WordEnd::Current) {
                let (this, next) = variate_pair(separate_final(current)?, separate(next)?);
                return Ok([NULL_SYLLABLE, this, next]);
            }
            if is_hangeul(Some(next))? {
                let (this, next) = variate_pair(separate(current)?, separate(next)?);
                return Ok([NULL_SYLLABLE, this, next]);
            }
            Ok([NULL_SYLLABLE, separate_final(current)?, NULL_SYLLABLE])
        }
        (Some(prev), None) => {
            let (first, this) = match word_end {
                Some(WordEnd::Current) => variate_pair(separate(prev)?, separate_final(current)?),
                Some(WordEnd::Prev) => variate_pair(separate_final(prev)?, separate(current)?),
                None => variate_pair(separate(prev)?, separate(current)?),
            };
            Ok([first, variate_final(this), NULL_SYLLABLE])
        }
        (Some(prev), Some(next)) => {
            let (first, this) = match word_end {
                Some(WordEnd::Current) => variate_pair(separate(prev)?, separate_final(current)?),
                Some(WordEnd::Prev) => variate_pair(separate_final(prev)?, separate(current)?),
                None => variate_pair(separate(prev)?, separate(current)?),
            };
            // C# fills the previous slot with the current syllable when the current note ends a word.
            let prev_slot = if word_end == Some(WordEnd::Current) { this } else { first };
            let (this, next) = variate_pair(this, separate(next)?);
            Ok([prev_slot, this, next])
        }
        (None, None) => Ok([NULL_SYLLABLE, separate_final(current)?, NULL_SYLLABLE]),
    }
}

/// `KoreanPhonemizerUtil.RomanizeNotes(groups, false)`: the lead lyric of every group after the
/// pronunciation rules. Neighbours only count when they touch the group.
pub fn romanize_notes(groups: &[Vec<Note>]) -> anyhow::Result<Vec<String>> {
    let group_end = |group: &[Note]| group[0].position + group.iter().map(|n| n.duration).sum::<i32>();
    let mut lyrics = Vec::with_capacity(groups.len());
    for (i, group) in groups.iter().enumerate() {
        let current = &group[0];
        let next = match groups.get(i + 1) {
            Some(next) if is_hangeul(Some(&next[0].lyric))? => Some(next),
            _ => None,
        };
        let prev_neighbour = i
            .checked_sub(1)
            .map(|p| &groups[p])
            .filter(|prev| group_end(prev) == current.position)
            .map(|prev| prev[0].lyric.as_str());
        let next_neighbour =
            next.filter(|next| next[0].position == group_end(group)).map(|next| next[0].lyric.as_str());

        if !is_hangeul(Some(&current.lyric))? {
            lyrics.push(current.lyric.clone());
            continue;
        }
        let syllables = variate(prev_neighbour, &current.lyric, next_neighbour)?;
        lyrics.push(merge(syllables[1]).trim().to_string());
    }
    Ok(lyrics)
}

/// Lead-note lyrics that C# rewrites in the runner's note arrays: `RomanizeNotes` in `SetUp`, and the
/// romaji conversion in `Process`. Later calls see the rewritten lyric on these notes, also when they
/// come as neighbours, so the rewrites are replayed on every note handed in.
#[derive(Default)]
pub struct LyricOverrides {
    by_position: HashMap<i32, (String, String)>,
}

impl LyricOverrides {
    pub fn clear(&mut self) {
        self.by_position.clear();
    }

    pub fn set_romanized(&mut self, groups: &[Vec<Note>]) -> anyhow::Result<()> {
        self.clear();
        let lyrics = romanize_notes(groups)?;
        for (group, lyric) in groups.iter().zip(lyrics) {
            if group[0].lyric != lyric {
                self.by_position.insert(group[0].position, (group[0].lyric.clone(), lyric));
            }
        }
        Ok(())
    }

    /// Records the lyric `note` (as handed in by the runner) has after `process` rewrote it.
    pub fn record(&mut self, note: &Note, lyric: &str) {
        self.by_position.insert(note.position, (note.lyric.clone(), lyric.to_string()));
    }

    pub fn apply<'a>(&self, note: &'a Note) -> Cow<'a, Note> {
        match self.by_position.get(&note.position) {
            Some((original, lyric)) if *original == note.lyric => Cow::Owned(Note { lyric: lyric.clone(), ..note.clone() }),
            _ => Cow::Borrowed(note),
        }
    }

    pub fn apply_group<'a>(&self, notes: &'a [Note]) -> Cow<'a, [Note]> {
        match self.apply(&notes[0]) {
            Cow::Borrowed(_) => Cow::Borrowed(notes),
            Cow::Owned(head) => {
                let mut group = notes.to_vec();
                group[0] = head;
                Cow::Owned(group)
            }
        }
    }
}

/// The notes a Korean phonemizer sees in one `process` call, with the C# lyric rewrites applied.
pub struct KoreanInput<'a> {
    pub notes: Cow<'a, [Note]>,
    pub prev: Option<Cow<'a, Note>>,
    pub next: Option<Cow<'a, Note>>,
    pub prev_neighbour: Option<Cow<'a, Note>>,
    pub next_neighbour: Option<Cow<'a, Note>>,
    /// Set to the Hangul lyric when `process` converted a romaji lead lyric, which C# writes back.
    pub converted_lyric: Option<String>,
}

impl KoreanInput<'_> {
    pub fn note(&self) -> &Note {
        &self.notes[0]
    }

    pub fn total_duration(&self) -> i32 {
        self.notes.iter().map(|n| n.duration).sum()
    }
}

/// A Korean phonemizer; [`KoreanPhonemizer`] adapts it to [`Phonemizer`].
pub trait KoreanProcess: Send {
    /// Whether `SetUp` runs `RomanizeNotes` over the lyrics.
    const ROMANIZES_LYRICS: bool;

    fn set_singer(&mut self, singer: Option<SingerRef>);

    fn set_up(&mut self, _ctx: &PhonemizerContext) {}

    fn legacy_mapping(&self) -> bool {
        false
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult>;
}

#[derive(Default)]
pub struct KoreanPhonemizer<T: KoreanProcess> {
    pub inner: T,
    overrides: LyricOverrides,
}

impl<T: KoreanProcess> KoreanPhonemizer<T> {
    pub fn new(inner: T) -> Self {
        KoreanPhonemizer { inner, overrides: LyricOverrides::default() }
    }
}

impl<T: KoreanProcess> Phonemizer for KoreanPhonemizer<T> {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.inner.set_singer(singer);
        Ok(())
    }

    fn legacy_mapping(&self) -> bool {
        self.inner.legacy_mapping()
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.overrides.clear();
        self.inner.set_up(ctx);
        if T::ROMANIZES_LYRICS && !groups.is_empty() {
            self.overrides.set_romanized(groups)?;
        }
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let overrides = &self.overrides;
        let mut input = KoreanInput {
            notes: overrides.apply_group(notes),
            prev: prev.map(|n| overrides.apply(n)),
            next: next.map(|n| overrides.apply(n)),
            prev_neighbour: prev_neighbour.map(|n| overrides.apply(n)),
            next_neighbour: next_neighbour.map(|n| overrides.apply(n)),
            converted_lyric: None,
        };
        let result = self.inner.process(&mut input, ctx);
        if let Some(lyric) = input.converted_lyric.take() {
            self.overrides.record(&notes[0], &lyric);
        }
        result
    }
}

pub fn require_singer(singer: &Option<SingerRef>) -> anyhow::Result<&SingerRef> {
    singer.as_ref().ok_or_else(null_reference_error)
}

/// `BaseKoreanPhonemizer.FindInOto` with `nullIfNotFound`: the mapped alias of `phoneme`, trying the
/// alternate, then the shifted tone, then the plain tone.
pub fn find_in_oto_or_none(singer: &SingerRef, phoneme: &str, note: &Note, ctx: &PhonemizerContext) -> Option<String> {
    if phoneme.is_empty() {
        return Some(String::new());
    }
    let attr = attr_at(note, 0);
    let color = attr.voice_color.unwrap_or_else(|| ctx.parent_voice_color());
    let tone_shift = attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
    let alt = alt_suffix(attr.alternate.or_else(|| ctx.parent_alternate()));
    let shifted_tone = note.tone + tone_shift;
    mapped_oto(singer, &format!("{phoneme}{alt}"), shifted_tone, &color)
        .or_else(|| mapped_oto(singer, phoneme, shifted_tone, &color))
        .or_else(|| mapped_oto(singer, phoneme, note.tone, &color))
        .map(|oto| oto.alias.clone())
}

/// `BaseKoreanPhonemizer.FindInOto`: the mapped alias, or `phoneme` itself when there is none.
pub fn find_in_oto(singer: &SingerRef, phoneme: &str, note: &Note, ctx: &PhonemizerContext) -> String {
    find_in_oto_or_none(singer, phoneme, note, ctx).unwrap_or_else(|| phoneme.to_string())
}

/// The end sound alias after `prev_sound` that the `GenerateEndSound` overrides look up: `"a R"`,
/// then `"aR"`, then the lyric itself.
pub fn end_sound_after(singer: &SingerRef, note: &Note, prev_sound: &str, ctx: &PhonemizerContext) -> PhonemizerResult {
    let end_sound = &note.lyric;
    if let Some(alias) = find_in_oto_or_none(singer, &format!("{prev_sound} {end_sound}"), note, ctx) {
        return result1(alias);
    }
    if let Some(alias) = find_in_oto_or_none(singer, &format!("{prev_sound}{end_sound}"), note, ctx) {
        return result1(alias);
    }
    result1(find_in_oto(singer, end_sound, note, ctx))
}

pub fn result1(first: String) -> PhonemizerResult {
    PhonemizerResult::simple(first)
}

/// `GenerateResult(first, second, totalDuration, totalDurationDivider)`.
pub fn result2(first: String, second: String, total_duration: i32, divider: i32) -> PhonemizerResult {
    PhonemizerResult {
        phonemes: vec![Phoneme::new(first, 0), Phoneme::new(second, total_duration - total_duration / divider)],
    }
}

/// `GenerateResult(first, second, totalDuration, secondPhonemePosition, totalDurationDivider)`.
pub fn result2_at(first: String, second: String, total_duration: i32, second_position: i32, divider: i32) -> PhonemizerResult {
    let second_position = total_duration - (total_duration / divider).min(second_position);
    PhonemizerResult { phonemes: vec![Phoneme::new(first, 0), Phoneme::new(second, second_position)] }
}

/// `GenerateResult(first, second, third, totalDuration, secondPhonemePosition, secondDivider, thirdDivider)`.
pub fn result3_at(
    phonemes: [String; 3],
    total_duration: i32,
    second_position: i32,
    second_divider: i32,
    third_divider: i32,
) -> PhonemizerResult {
    let [first, second, third] = phonemes;
    PhonemizerResult {
        phonemes: vec![
            Phoneme::new(first, 0),
            Phoneme::new(second, total_duration - (total_duration / second_divider).min(second_position)),
            Phoneme::new(third, total_duration - total_duration / third_divider),
        ],
    }
}

const VC_LENGTH_SHORT: i32 = 90;

/// Hint fallbacks between CV/CVC style `"a a"` and CBNN style `"a"` vowels. Built in the C# loop order,
/// so a bare vowel maps to the last written `"eu x"`.
static VV_DICTIONARY: Lazy<HashMap<String, String>> = Lazy::new(|| {
    let sources = ["a", "i", "u", "e", "o", "eo", "eu"];
    let mut dictionary = HashMap::new();
    for i in 0..7 {
        for j in (0..7).rev() {
            dictionary.insert(format!("{} {}", sources[i], sources[j]), sources[j].to_string());
            dictionary.insert(sources[j].to_string(), format!("{} {}", sources[i], sources[j]));
        }
    }
    dictionary
});

/// `BaseKoreanPhonemizer.RenderPhoneticHint`: the phonemes of a `,`-separated phonetic hint.
pub fn render_phonetic_hint(
    singer: &SingerRef,
    note: &Note,
    total_duration: i32,
    ctx: &PhonemizerContext,
) -> Option<PhonemizerResult> {
    let hints: Vec<&str> = note.phonetic_hint.as_deref()?.split(',').map(str::trim).collect();
    let count = hints.len() as i32;
    let evenly_spaced = |i: i32| total_duration - (total_duration / count) * (count - i);
    let phonemes = hints
        .iter()
        .enumerate()
        .map(|(i, hint)| {
            let i = i as i32;
            if let Some(alias) = find_in_oto_or_none(singer, hint, note, ctx) {
                let is_last_end_sound = i == count - 1 && (hint.ends_with('-') || hint.ends_with('R'));
                let position = if i == 0 {
                    0
                } else if is_last_end_sound {
                    total_duration - VC_LENGTH_SHORT.min(total_duration / 8)
                } else if count == 2 {
                    total_duration - total_duration / 3
                } else {
                    evenly_spaced(i)
                };
                return Phoneme::new(alias, position);
            }
            if let Some(fallback) = VV_DICTIONARY.get(*hint) {
                let position = if count == 2 { total_duration - total_duration / 3 } else { evenly_spaced(i) };
                return Phoneme::new(find_in_oto(singer, fallback, note, ctx), position);
            }
            Phoneme::new(*hint, evenly_spaced(i))
        })
        .collect();
    Some(PhonemizerResult { phonemes })
}

/// `BaseKoreanPhonemizer.ConvertRomajiNoteToHangeul`: when the lead lyric is Korean romaji, the notes
/// with that lyric in Hangul and the neighbours' lyrics parsed the same way. C# parses both neighbours
/// only when there is a previous one, and a neighbour that is not romaji is left with a null lyric.
pub struct RomajiConversion {
    pub notes: Vec<Note>,
    pub prev_lyric: Option<Option<String>>,
    pub next_lyric: Option<Option<String>>,
}

pub fn convert_romaji_note_to_hangeul(
    notes: &[Note],
    prev_neighbour: Option<&Note>,
    next_neighbour: Option<&Note>,
) -> anyhow::Result<Option<RomajiConversion>> {
    let lyric = &notes[0].lyric;
    if !is_korean_romaji(Some(lyric))? {
        return Ok(None);
    }
    let mut converted = notes.to_vec();
    converted[0].lyric = try_parse_korean_romaji(Some(lyric)).unwrap_or_default();
    let keep = |n: Option<&Note>| n.map(|n| Some(n.lyric.clone()));
    let (prev_lyric, next_lyric) = match prev_neighbour {
        Some(prev) => (
            Some(try_parse_korean_romaji(Some(&prev.lyric))),
            next_neighbour.map(|next| try_parse_korean_romaji(Some(&next.lyric))),
        ),
        None => (None, keep(next_neighbour)),
    };
    Ok(Some(RomajiConversion { notes: converted, prev_lyric, next_lyric }))
}

/// Neighbour lyrics handed to `ConvertPhonemes`: `None` without a neighbour, `Some(None)` for a
/// neighbour whose lyric the romaji conversion made null.
pub struct Neighbours<'a> {
    pub prev: Option<Option<&'a str>>,
    pub next: Option<Option<&'a str>>,
}

/// The parts `BaseKoreanPhonemizer` subclasses implement.
pub trait BaseKorean {
    fn singer(&self) -> &Option<SingerRef>;

    /// Lets non-Hangul lyrics reach `convert_phonemes`.
    fn additional_test(&self, _lyric: &str) -> bool {
        false
    }

    fn convert_phonemes(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        neighbours: Neighbours,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult>;

    fn generate_end_sound(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        prev_neighbour: Option<&Note>,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult>;
}

/// `BaseKoreanPhonemizer.Process`: phonetic hint, then romaji, then Hangul, then end sounds.
pub fn base_korean_process<T: BaseKorean>(
    this: &mut T,
    input: &mut KoreanInput,
    ctx: &PhonemizerContext,
) -> anyhow::Result<PhonemizerResult> {
    let singer = require_singer(this.singer())?.clone();
    if let Some(result) = render_phonetic_hint(&singer, input.note(), input.total_duration(), ctx) {
        return Ok(result);
    }

    let prev = input.prev.as_deref();
    let next = input.next.as_deref();
    let prev_neighbour = input.prev_neighbour.as_deref();
    let next_neighbour = input.next_neighbour.as_deref();
    if let Some(conversion) = convert_romaji_note_to_hangeul(&input.notes, prev_neighbour, next_neighbour)? {
        input.converted_lyric = Some(conversion.notes[0].lyric.clone());
        let neighbours = Neighbours {
            prev: conversion.prev_lyric.as_ref().map(Option::as_deref),
            next: conversion.next_lyric.as_ref().map(Option::as_deref),
        };
        return this.convert_phonemes(&singer, &conversion.notes, prev, next, neighbours, ctx);
    }

    let lyric = input.note().lyric.as_str();
    let is_hangeul_lyric = is_hangeul(Some(lyric))?;
    if is_hangeul_lyric || this.additional_test(lyric) {
        let neighbours = Neighbours {
            prev: prev_neighbour.map(|n| Some(n.lyric.as_str())),
            next: next_neighbour.map(|n| Some(n.lyric.as_str())),
        };
        return this.convert_phonemes(&singer, &input.notes, prev, next, neighbours, ctx);
    }
    this.generate_end_sound(&singer, &input.notes, prev_neighbour, ctx)
}
