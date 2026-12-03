//! `KoreanCBNNPhonemizer`.

use openutau_core::api::{Note, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use crate::base::korean::{
    base_korean_process, contains_key, drop_last_char, end_sound_after, find_in_oto, find_in_oto_or_none,
    is_nasal_sound, lookup, result1, result2, result2_at, result3_at, separate, variate, BaseKorean, KoreanInput,
    KoreanPhonemizer, KoreanProcess, Neighbours, Syllable, HARD_BATCHIMS, PLAIN_VOWELS,
};

pub(super) const FIRST_CONSONANTS: [(&str, &str); 20] = [
    ("ㄱ", "g"),
    ("ㄲ", "gg"),
    ("ㄴ", "n"),
    ("ㄷ", "d"),
    ("ㄸ", "dd"),
    ("ㄹ", "r"),
    ("ㅁ", "m"),
    ("ㅂ", "b"),
    ("ㅃ", "bb"),
    ("ㅅ", "s"),
    ("ㅆ", "ss"),
    ("ㅇ", ""),
    ("ㅈ", "j"),
    ("ㅉ", "jj"),
    ("ㅊ", "ch"),
    ("ㅋ", "k"),
    ("ㅌ", "t"),
    ("ㅍ", "p"),
    ("ㅎ", "h"),
    ("null", ""),
];

const MIDDLE_VOWELS: [(&str, [&str; 3]); 22] = [
    ("ㅏ", ["a", "", "a"]),
    ("ㅐ", ["e", "", "e"]),
    ("ㅑ", ["ya", "y", "a"]),
    ("ㅒ", ["ye", "y", "e"]),
    ("ㅓ", ["eo", "", "eo"]),
    ("ㅔ", ["e", "", "e"]),
    ("ㅕ", ["yeo", "y", "eo"]),
    ("ㅖ", ["ye", "y", "e"]),
    ("ㅗ", ["o", "", "o"]),
    ("ㅘ", ["wa", "w", "a"]),
    ("ㅙ", ["we", "w", "e"]),
    ("ㅚ", ["we", "w", "e"]),
    ("ㅛ", ["yo", "y", "o"]),
    ("ㅜ", ["u", "", "u"]),
    ("ㅝ", ["weo", "w", "eo"]),
    ("ㅞ", ["we", "w", "e"]),
    ("ㅟ", ["wi", "w", "i"]),
    ("ㅠ", ["yu", "y", "u"]),
    ("ㅡ", ["eu", "", "eu"]),
    ("ㅢ", ["i", "", "i"]),
    ("ㅣ", ["i", "", "i"]),
    ("null", ["", "", ""]),
];

/// Final consonant symbol and the digit CBNN appends to CV aliases of syllables with that final.
pub(super) const LAST_CONSONANTS: [(&str, [&str; 2]); 29] = [
    ("ㄱ", ["k", ""]),
    ("ㄲ", ["k", ""]),
    ("ㄳ", ["k", ""]),
    ("ㄴ", ["n", "2"]),
    ("ㄵ", ["n", "2"]),
    ("ㄶ", ["n", "2"]),
    ("ㄷ", ["t", "1"]),
    ("ㄹ", ["l", "4"]),
    ("ㄺ", ["k", ""]),
    ("ㄻ", ["m", "1"]),
    ("ㄼ", ["l", "4"]),
    ("ㄽ", ["l", "4"]),
    ("ㄾ", ["l", "4"]),
    ("ㄿ", ["p", "1"]),
    ("ㅀ", ["l", "4"]),
    ("ㅁ", ["m", "1"]),
    ("ㅂ", ["p", "1"]),
    ("ㅄ", ["p", "1"]),
    ("ㅅ", ["t", "1"]),
    ("ㅆ", ["t", "1"]),
    ("ㅇ", ["ng", "3"]),
    ("ㅈ", ["t", "1"]),
    ("ㅊ", ["t", "1"]),
    ("ㅋ", ["k", ""]),
    ("ㅌ", ["t", "1"]),
    ("ㅍ", ["p", "1"]),
    ("ㅎ", ["t", "1"]),
    (" ", ["", ""]),
    ("null", ["", ""]),
];

/// The vowel of `sound` when it is a vowel, otherwise its final consonant symbol.
fn sound_before_end(sound: &str) -> anyhow::Result<&'static str> {
    if contains_key(&MIDDLE_VOWELS, sound) {
        return Ok(lookup(&MIDDLE_VOWELS, sound)?[2]);
    }
    Ok(lookup(&LAST_CONSONANTS, sound)?[0])
}

#[derive(Default)]
pub struct KoreanCbnn {
    singer: Option<SingerRef>,
}

pub type KoreanCbnnPhonemizer = KoreanPhonemizer<KoreanCbnn>;

#[allow(clippy::too_many_arguments)]
fn convert_for_cbnn(
    singer: &SingerRef,
    notes: &[Note],
    prev_lyric: Syllable,
    this_lyric: Syllable,
    next_lyric: Syllable,
    has_next_neighbour: bool,
    ctx: &PhonemizerContext,
) -> anyhow::Result<PhonemizerResult> {
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let note = &notes[0];
        let find = |phoneme: &str| find_in_oto(singer, phoneme, note, ctx);
        let exists = |phoneme: &str| find_in_oto_or_none(singer, phoneme, note, ctx).is_some();

        let sound = if this_lyric[2] == " " { this_lyric[1] } else { this_lyric[2] };
        let end_sound = format!("{} -", sound_before_end(sound)?);

        let needs_vv = prev_lyric[2] == " " && this_lyric[0] == "ㅇ" && PLAIN_VOWELS.contains(&this_lyric[1]);
        let needs_front_cv = prev_lyric[0] == "null"
            || prev_lyric[1] == "null"
            || (prev_lyric[2] != "null" && HARD_BATCHIMS.contains(&prev_lyric[2]) && prev_lyric[2] != "ㅁ");
        let is_relaxed_vc = next_lyric[0] == "null"
            || next_lyric[1] == "null"
            || (this_lyric[2] == next_lyric[0] && (is_nasal_sound(this_lyric[2]) || this_lyric[2] == "ㄹ"));
        let needs_end_sound = (next_lyric[0] == "null" || next_lyric[1] == "null") && !has_next_neighbour;

        let this_vowel = lookup(&MIDDLE_VOWELS, this_lyric[1])?;
        let (vowel_head, vowel_tail) = (this_vowel[1], this_vowel[2]);
        let last = lookup(&LAST_CONSONANTS, this_lyric[2])?;
        let next_first = lookup(&FIRST_CONSONANTS, next_lyric[0])?;
        let next_vowel_head = lookup(&MIDDLE_VOWELS, next_lyric[1])?[1];

        let mut cv = format!("{}{vowel_head}{vowel_tail}{}", lookup(&FIRST_CONSONANTS, this_lyric[0])?, last[1]);
        if !exists(&cv) {
            cv = drop_last_char(&cv)?;
        }
        let mut vc = format!("{vowel_tail} {next_first}{next_vowel_head}");
        let vv = format!("{} {vowel_tail}", lookup(&MIDDLE_VOWELS, prev_lyric[1])?[2]);
        let vsv = format!("{vowel_tail} {next_vowel_head}");
        let needs_vsv =
            this_lyric[2] == " " && next_lyric[0] == "ㅇ" && !PLAIN_VOWELS.contains(&next_lyric[1]) && exists(&vsv);
        let mut needs_vc = this_lyric[2] == " " && next_lyric[0] != "ㅇ" && next_lyric[0] != "null";

        let front_cv = [format!("- {cv}"), format!("-{cv}")].into_iter().find(|c| exists(c)).unwrap_or_else(|| cv.clone());

        if !exists(&vc) {
            if vc.ends_with('w') || vc.ends_with('y') {
                vc = drop_last_char(&vc)?;
            }
            if !exists(&vc) {
                needs_vc = false;
            }
        }

        if needs_vv {
            cv = vv;
        }
        let first = if needs_front_cv { find(&front_cv) } else { find(&cv) };

        if this_lyric[2] == " " && needs_vc {
            return Ok(result2_at(first, find(&vc), total_duration, 120, 3));
        }
        if this_lyric[2] == " " && needs_vsv {
            return Ok(result2_at(first, find(&vsv), total_duration, 120, 3));
        }
        if this_lyric[2] == " " {
            if needs_end_sound {
                return Ok(result2(first, find(&end_sound), total_duration, 8));
            }
            return Ok(result1(first));
        }

        let batchim = find(&format!("{vowel_tail}{}", last[0]));
        if is_relaxed_vc {
            return Ok(result2_at(first, batchim, total_duration, 120, 8));
        }
        let is_sonorant_batchim = this_lyric[2] == "ㅁ" || !HARD_BATCHIMS.contains(&this_lyric[2]);
        if is_sonorant_batchim {
            return Ok(result3_at([first, batchim, find(&end_sound)], total_duration, 120, 2, 3));
        }
        Ok(result2_at(first, batchim, total_duration, 120, 5))
}

impl BaseKorean for KoreanCbnn {
    fn singer(&self) -> &Option<SingerRef> {
        &self.singer
    }

    fn convert_phonemes(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        neighbours: Neighbours,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let [prev_lyric, this_lyric, next_lyric] =
            variate(neighbours.prev.flatten(), &notes[0].lyric, neighbours.next.flatten())?;
        convert_for_cbnn(singer, notes, prev_lyric, this_lyric, next_lyric, neighbours.next.is_some(), ctx)
    }

    fn generate_end_sound(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        prev_neighbour: Option<&Note>,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let Some(prev_neighbour) = prev_neighbour else {
            return Ok(result1(find_in_oto(singer, &note.lyric, note, ctx)));
        };
        let prev_lyric = separate(&prev_neighbour.lyric)?;
        let sound = if prev_lyric[2] == " " { prev_lyric[1] } else { prev_lyric[2] };
        Ok(end_sound_after(singer, note, sound_before_end(sound)?, ctx))
    }
}

impl KoreanProcess for KoreanCbnn {
    const ROMANIZES_LYRICS: bool = false;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        self.singer = singer;
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        base_korean_process(self, input, ctx)
    }
}
