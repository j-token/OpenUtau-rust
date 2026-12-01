//! `KoreanCVVCPhonemizer` (KoreanCVVCStandardPronunciationPhonemizer.cs), which also takes the English
//! style syllables `th`, `v`, `f` and `rr` followed by a Korean vowel.

use once_cell::sync::Lazy;
use openutau_core::api::{Note, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use crate::base::korean::{
    base_korean_process, contains_key, drop_last_char, end_sound_after, find_in_oto, find_in_oto_or_none, is_hangeul,
    lookup, null_reference_error, result1, result2, result2_at, result3_at, separate, variate, BaseKorean,
    KoreanInput, KoreanPhonemizer, KoreanProcess, Neighbours, Syllable, NULL_SYLLABLE, PLAIN_VOWELS,
};
use crate::util::to_lower_invariant;

const FIRST_CONSONANTS: [(&str, &str); 24] = [
    ("ㄱ", "g"),
    ("ㄲ", "kk"),
    ("ㄴ", "n"),
    ("ㄷ", "d"),
    ("ㄸ", "tt"),
    ("ㄹ", "r"),
    ("ㅁ", "m"),
    ("ㅂ", "b"),
    ("ㅃ", "pp"),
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
    ("th", "th"),
    ("v", "v"),
    ("f", "f"),
    ("rr", "rr"),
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
    ("ㅢ", ["eui", "", "i"]),
    ("ㅣ", ["i", "", "i"]),
    ("null", ["", "", ""]),
];

/// ㅋ maps to `L` in C#, kept as is.
const LAST_CONSONANTS: [(&str, &str); 29] = [
    ("ㄱ", "K"),
    ("ㄲ", "K"),
    ("ㄳ", "K"),
    ("ㄴ", "n"),
    ("ㄵ", "n"),
    ("ㄶ", "n"),
    ("ㄷ", "T"),
    ("ㄹ", "l"),
    ("ㄺ", "K"),
    ("ㄻ", "m"),
    ("ㄼ", "l"),
    ("ㄽ", "l"),
    ("ㄾ", "l"),
    ("ㄿ", "P"),
    ("ㅀ", "l"),
    ("ㅁ", "m"),
    ("ㅂ", "P"),
    ("ㅄ", "P"),
    ("ㅅ", "T"),
    ("ㅆ", "T"),
    ("ㅇ", "ng"),
    ("ㅈ", "T"),
    ("ㅊ", "T"),
    ("ㅋ", "L"),
    ("ㅌ", "T"),
    ("ㅍ", "P"),
    ("ㅎ", "T"),
    (" ", ""),
    ("null", ""),
];

/// Final consonant spelled after an English style syllable, e.g. the `ng` of `theong`.
const BATCHIM_ROMAJI: [(&str, &str); 10] = [
    ("K", "ㄱ"),
    ("k", "ㄱ"),
    ("T", "ㄷ"),
    ("t", "ㄷ"),
    ("P", "ㅂ"),
    ("p", "ㅂ"),
    ("ng", "ㅇ"),
    ("n", "ㄴ"),
    ("l", "ㄹ"),
    ("m", "ㅁ"),
];

const EN_PHONEME_GROUPS: [&str; 12] = [
    "theui=th,ㅢ theu=th,ㅡ theo=th,ㅓ tha=th,ㅏ thi=th,ㅣ thu=th,ㅜ the=th,ㅔ tho=th,ㅗ",
    "thyeo=th,ㅕ thya=th,ㅑ thyu=th,ㅜ thye=th,ㅖ thyo=th,ㅛ",
    "thweo=th,ㅝ thwa=th,ㅘ thwi=th,ㅟ thwe=th,ㅞ",
    "veui=v,ㅢ veu=v,ㅡ veo=v,ㅓ va=v,ㅏ vi=v,ㅣ vu=v,ㅜ ve=v,ㅔ vo=v,ㅗ",
    "vyeo=v,ㅕ vya=v,ㅑ vyu=v,ㅜ vye=v,ㅖ vyo=v,ㅛ",
    "vweo=v,ㅝ vwa=v,ㅘ vwi=v,ㅟ vwe=v,ㅞ",
    "feui=f,ㅢ feu=f,ㅡ feo=f,ㅓ fa=f,ㅏ fi=f,ㅣ fu=f,ㅜ fe=f,ㅔ fo=f,ㅗ",
    "fyeo=f,ㅕ fya=f,ㅑ fyu=f,ㅜ fye=f,ㅖ fyo=f,ㅛ",
    "fweo=f,ㅝ fwa=f,ㅘ fwi=f,ㅟ fwe=f,ㅞ",
    "rreui=rr,ㅢ rreu=rr,ㅡ rreo=rr,ㅓ rra=rr,ㅏ rri=rr,ㅣ rru=rr,ㅜ rre=rr,ㅔ rro=rr,ㅗ",
    "rryeo=rr,ㅕ rrya=rr,ㅑ rryu=rr,ㅜ rrye=rr,ㅖ rryo=rr,ㅛ",
    "rrweo=rr,ㅝ rrwa=rr,ㅘ rrwi=rr,ㅟ rrwe=rr,ㅞ",
];

struct EnSpelling {
    grapheme: &'static str,
    consonant: &'static str,
    vowel: &'static str,
}

static EN_PHONEMES: Lazy<Vec<Vec<EnSpelling>>> = Lazy::new(|| {
    EN_PHONEME_GROUPS
        .iter()
        .map(|group| {
            group
                .split(' ')
                .map(|entry| {
                    let (grapheme, phones) = entry.split_once('=').expect("static table");
                    let (consonant, vowel) = phones.split_once(',').expect("static table");
                    EnSpelling { grapheme, consonant, vowel }
                })
                .collect()
        })
        .collect()
});

fn is_en_phoneme(phoneme: &str) -> bool {
    ["rr", "th", "f", "v"].iter().any(|prefix| phoneme.starts_with(prefix))
}

struct EnMatch {
    consonant: &'static str,
    vowel: &'static str,
    batchim: &'static str,
}

/// The first spelling `lyric` starts with. C# shares one `exitLoop` flag between the searches for the
/// current, previous and next lyric: a match in the last group leaves it set, which makes the following
/// search stop before looking at anything.
fn match_en_phoneme(lyric: &str, exit_loop: &mut bool) -> anyhow::Result<Option<EnMatch>> {
    let mut found = None;
    for group in EN_PHONEMES.iter() {
        if *exit_loop {
            *exit_loop = false;
            break;
        }
        let Some(spelling) = group.iter().find(|s| lyric.starts_with(s.grapheme)) else {
            continue;
        };
        let rest = &lyric[spelling.grapheme.len()..];
        let batchim = if rest.is_empty() { " " } else { lookup(&BATCHIM_ROMAJI, rest)? };
        found = Some(EnMatch { consonant: spelling.consonant, vowel: spelling.vowel, batchim });
        *exit_loop = true;
    }
    Ok(found)
}

fn sound_before_end(sound: &str) -> anyhow::Result<&'static str> {
    if contains_key(&MIDDLE_VOWELS, sound) {
        return Ok(lookup(&MIDDLE_VOWELS, sound)?[2]);
    }
    lookup(&LAST_CONSONANTS, sound)
}

#[derive(Default)]
pub struct KoreanCvvc {
    singer: Option<SingerRef>,
}

pub type KoreanCvvcPhonemizer = KoreanPhonemizer<KoreanCvvc>;

#[allow(clippy::too_many_arguments)]
fn convert_for_cvvc(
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
    let end_sound = format!("{} R", sound_before_end(sound)?);

    let needs_front_cv = prev_lyric[0] == "null" || prev_lyric[1] == "null";
    let needs_end_sound = (next_lyric[0] == "null" || next_lyric[1] == "null") && !has_next_neighbour;
    let this_vowel = lookup(&MIDDLE_VOWELS, this_lyric[1])?;
    let (vowel_head, vowel_tail) = (this_vowel[1], this_vowel[2]);

    let mut cv = if this_lyric[0] == "ㄹ" && prev_lyric[2] == "ㄹ" {
        format!("l{}", this_vowel[0])
    } else {
        format!("{}{}", lookup(&FIRST_CONSONANTS, this_lyric[0])?, this_vowel[0])
    };
    let next_first = lookup(&FIRST_CONSONANTS, next_lyric[0])?;
    let next_vowel_head = lookup(&MIDDLE_VOWELS, next_lyric[1])?[1];
    let mut vc = format!("{vowel_tail} {next_first}{next_vowel_head}");
    let mut vv = format!("{} {vowel_head}{vowel_tail}", lookup(&MIDDLE_VOWELS, prev_lyric[1])?[2]);
    let vsv = format!("{vowel_tail} {next_vowel_head}");

    let mut needs_vv = prev_lyric[2] == " " && this_lyric[0] == "ㅇ";
    if prev_lyric[2] == "ㅇ" && this_lyric[0] == "ㅇ" {
        needs_vv = true;
        vv = format!("{} {vowel_head}{vowel_tail}", lookup(&LAST_CONSONANTS, "ㅇ")?);
    }
    let mut needs_vsv =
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

    if needs_vv && exists(&vv) {
        cv = vv;
        needs_vsv = false;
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

    let last = lookup(&LAST_CONSONANTS, this_lyric[2])?;
    let mut batchim = format!("{vowel_tail} {last}");
    if !exists(&batchim) {
        batchim = to_lower_invariant(&batchim);
    }

    if next_lyric[0] == "null" || next_lyric[0] == "ㅇ" {
        return Ok(result2(first, find(&batchim), total_duration, 8));
    }
    let mut cc = format!("{last} {next_first}{next_vowel_head}");
    if !exists(&cc) && (cc.ends_with('w') || cc.ends_with('y')) {
        cc = drop_last_char(&cc)?;
    }

    if exists(&cc) {
        return Ok(result3_at([first, find(&batchim), find(&cc)], total_duration, 120, 2, 3));
    }
    // C# builds the front CV result here and drops it, so this always starts with the plain CV.
    Ok(result2_at(find(&cv), find(&batchim), total_duration, 120, 5))
}

impl BaseKorean for KoreanCvvc {
    fn singer(&self) -> &Option<SingerRef> {
        &self.singer
    }

    fn additional_test(&self, lyric: &str) -> bool {
        is_en_phoneme(lyric)
    }

    fn convert_phonemes(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        neighbours: Neighbours,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let lyric = notes[0].lyric.as_str();
        let mut exit_loop = false;
        let mut current_en = None;
        if is_en_phoneme(lyric) {
            current_en = match_en_phoneme(lyric, &mut exit_loop)?;
        }
        let mut prev_en = None;
        if let Some(prev) = prev.filter(|n| is_en_phoneme(&n.lyric)) {
            prev_en = match_en_phoneme(&prev.lyric, &mut exit_loop)?;
        }
        let mut next_en = None;
        if let Some(next) = next.filter(|n| is_en_phoneme(&n.lyric)) {
            next_en = match_en_phoneme(&next.lyric, &mut exit_loop)?;
        }

        let is_hangeul_lyric = is_hangeul(Some(lyric))?;
        if !is_hangeul_lyric && current_en.is_none() && prev_en.is_none() && next_en.is_none() {
            return Ok(result1(find_in_oto(singer, lyric, &notes[0], ctx)));
        }

        let lyrics = if is_hangeul_lyric {
            variate(neighbours.prev.flatten(), lyric, neighbours.next.flatten())?
        } else {
            let korean_neighbour = |neighbour: Option<Option<&str>>| -> anyhow::Result<Syllable> {
                match neighbour {
                    None => Ok(NULL_SYLLABLE),
                    Some(None) => Err(null_reference_error()),
                    Some(Some(lyric)) if is_en_phoneme(lyric) => Ok(NULL_SYLLABLE),
                    Some(Some(lyric)) => Ok(variate(None, lyric, None)?[1]),
                }
            };
            [korean_neighbour(neighbours.prev)?, NULL_SYLLABLE, korean_neighbour(neighbours.next)?]
        };

        // C# writes the next syllable's final consonant into the previous syllable's slot and leaves the
        // next one empty.
        let mut prev_lyric = match &prev_en {
            Some(en) => [en.consonant, en.vowel, next_en.as_ref().map_or(en.batchim, |next| next.batchim)],
            None => lyrics[0],
        };
        let mut this_lyric = match &current_en {
            Some(en) => [en.consonant, en.vowel, en.batchim],
            None => lyrics[1],
        };
        let next_lyric = match &next_en {
            Some(en) => [en.consonant, en.vowel, ""],
            None => lyrics[2],
        };

        if this_lyric[0] == "null" {
            return Ok(result1(find_in_oto(singer, lyric, &notes[0], ctx)));
        }
        if prev_lyric[2] != " " && prev_en.is_some() && this_lyric[0] == "ㅇ" {
            this_lyric[0] = prev_lyric[2];
            prev_lyric[2] = " ";
        }
        convert_for_cvvc(singer, notes, prev_lyric, this_lyric, next_lyric, neighbours.next.is_some(), ctx)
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

impl KoreanProcess for KoreanCvvc {
    const ROMANIZES_LYRICS: bool = false;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        self.singer = singer;
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        base_korean_process(self, input, ctx)
    }
}
