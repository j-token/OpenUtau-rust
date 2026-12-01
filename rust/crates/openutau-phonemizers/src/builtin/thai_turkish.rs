//! `OpenUtau.Plugin.Builtin.ThaiVCCVPhonemizer` and `TurkishCVVCPhonemizer`.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_core::api::{
    Note, Phoneme, PhonemeExpression, Phonemizer, PhonemizerContext, PhonemizerResult,
};
use openutau_core::ustx::abbr::VOL;
use openutau_core::ustx::{SingerRef, UOto};
use regex::Regex;

use crate::base::{alt_suffix, attr_at, mapped_oto};
use crate::util::nfc;

const TH_VOWELS: [&str; 14] = ["a", "i", "u", "e", "o", "@", "Q", "3", "6", "1", "ia", "ua", "I", "8"];
const TH_DIPHTHONGS: [&str; 3] = ["r", "l", "w"];
const TH_CONSONANTS: [&str; 20] = [
    "b", "ch", "d", "f", "g", "h", "j", "k", "kh", "l", "m", "n", "p", "ph", "r", "s", "t", "th", "w", "y",
];

static TH_VOWEL_PATTERNS: Lazy<Vec<(Regex, &'static str)>> = Lazy::new(|| {
    let entries: &[(&str, &str)] = &[
        ("เcือะ", "6"), ("เcือx", "6"), ("แcะ", "@"), ("แcx", "@"), ("เcอะ", "3"), ("เcอ", "3"),
        ("ไc", "I"), ("ใc", "I"), ("เcาะ", "Q"), ("cอx", "Q"), ("cืx", "1"), ("cึx", "1"),
        ("cือ", "1"), ("cะ", "a"), ("cัx", "a"), ("cาx", "a"), ("เcา", "8"), ("เcะ", "e"),
        ("เcx", "e"), ("cิx", "i"), ("cีx", "i"), ("เcียะ", "ia"), ("เcียx", "ia"), ("โcะ", "o"),
        ("โcx", "o"), ("cุx", "u"), ("cูx", "u"), ("cัวะ", "ua"), ("cัว", "ua"), ("cำ", "am"),
        ("เcิx", "3"), ("เcิ", "3"),
    ];
    entries
        .iter()
        .map(|(k, v)| {
            let pat = format!(
                "^{}$",
                k.replace('c', "([ก-ฮ][ลรว]?|อ[ย]?|ห[ก-ฮ]?)").replace('x', "([ก-ฮ]?)")
            );
            (Regex::new(&pat).unwrap(), *v)
        })
        .collect()
});

static TH_HAS_CONSONANT: Lazy<Regex> = Lazy::new(|| Regex::new("[ก-ฮ]").unwrap());
static TH_SILENT: Lazy<Regex> = Lazy::new(|| Regex::new(".์").unwrap());
static TH_TONE: Lazy<Regex> = Lazy::new(|| Regex::new("[่้๊๋็]").unwrap());

static TH_C_MAP: Lazy<HashMap<char, &'static str>> = Lazy::new(|| {
    [
        ('ก', "k"), ('ข', "kh"), ('ค', "kh"), ('ฆ', "kh"), ('ฅ', "kh"), ('ฃ', "kh"),
        ('จ', "j"), ('ฉ', "ch"), ('ช', "ch"), ('ฌ', "ch"),
        ('ฎ', "d"), ('ด', "d"), ('ต', "t"), ('ฏ', "t"),
        ('ถ', "th"), ('ฐ', "th"), ('ฑ', "th"), ('ธ', "th"), ('ท', "th"),
        ('บ', "b"), ('ป', "p"), ('พ', "ph"), ('ผ', "ph"), ('ภ', "ph"), ('ฟ', "f"), ('ฝ', "f"),
        ('ห', "h"), ('ฮ', "h"),
        ('ม', "m"), ('น', "n"), ('ณ', "n"), ('ร', "r"), ('ล', "l"), ('ฤ', "r"),
        ('ส', "s"), ('ศ', "s"), ('ษ', "s"), ('ซ', "s"),
        ('ง', "g"), ('ย', "y"), ('ญ', "y"), ('ว', "w"), ('ฬ', "r"),
    ]
    .into_iter()
    .collect()
});

static TH_X_MAP: Lazy<HashMap<char, &'static str>> = Lazy::new(|| {
    [
        ('บ', "b"), ('ป', "b"), ('พ', "b"), ('ฟ', "b"), ('ภ', "b"),
        ('ด', "d"), ('จ', "d"), ('ช', "d"), ('ซ', "d"), ('ฎ', "d"), ('ฏ', "d"), ('ฐ', "d"),
        ('ฑ', "d"), ('ฒ', "d"), ('ต', "d"), ('ถ', "d"), ('ท', "d"), ('ธ', "d"), ('ศ', "d"), ('ษ', "d"), ('ส', "d"),
        ('ก', "k"), ('ข', "k"), ('ค', "k"), ('ฆ', "k"),
        ('ว', "w"), ('ย', "y"),
        ('น', "n"), ('ญ', "n"), ('ณ', "n"), ('ร', "n"), ('ล', "n"), ('ฬ', "n"),
        ('ง', "g"), ('ม', "m"),
    ]
    .into_iter()
    .collect()
});

#[derive(Default)]
struct ThaiParts {
    consonant: Option<String>,
    diphthong: Option<String>,
    vowel: Option<String>,
    ending_consonant: Option<String>,
}

#[derive(Default)]
pub struct ThaiVccvPhonemizer {
    singer: Option<SingerRef>,
}

impl ThaiVccvPhonemizer {
    fn check_oto(&self, inputs: &[String], note: &Note, ctx: &PhonemizerContext) -> Option<Arc<UOto>> {
        let singer = self.singer.as_ref()?;
        let attr = attr_at(note, 0);
        let tone = note.tone + attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let color = attr.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        for test in inputs {
            if let Some(oto) = mapped_oto(singer, test, tone, &color) {
                return Some(oto);
            }
        }
        None
    }

    fn convert_c(input: &str) -> String {
        let chars: Vec<char> = input.chars().collect();
        if chars.is_empty() {
            return String::new();
        }
        if let Some(&first) = TH_C_MAP.get(&chars[0]) {
            if let Some(&second) = chars.get(1).and_then(|c| TH_C_MAP.get(c)) {
                return format!("{first}{second}");
            }
            return first.to_string();
        }
        input.to_string()
    }

    fn convert_x(input: &str) -> String {
        let Some(first) = input.chars().next() else {
            return String::new();
        };
        TH_X_MAP.get(&first).map(|s| (*s).to_string()).unwrap_or_else(|| input.to_string())
    }

    fn word_to_phonemes(input: &str) -> String {
        let s = input.replace(' ', "");
        let s = TH_SILENT.replace_all(&s, "");
        let s = TH_TONE.replace_all(&s, "").into_owned();
        if !TH_HAS_CONSONANT.is_match(&s) {
            return s;
        }
        for (re, val) in TH_VOWEL_PATTERNS.iter() {
            if let Some(caps) = re.captures(&s) {
                let mut c = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let x = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                let c_chars: Vec<char> = c.chars().collect();
                if c_chars.len() >= 2 && (c_chars[0] == 'ห' || c_chars[0] == 'อ') {
                    c = &c[c_chars[0].len_utf8()..];
                }
                let cc = Self::convert_c(c);
                let xc = Self::convert_x(x);
                if *val == "a" && s.contains('ั') && x == "ว" {
                    return format!("{cc}ua");
                }
                if *val == "e" && x == "ย" {
                    return format!("{cc}3{xc}");
                }
                return format!("{cc}{val}{xc}");
            }
        }
        let chars: Vec<char> = s.chars().collect();
        match chars.len() {
            1 => format!("{}Q", Self::convert_c(&s)),
            2 => format!("{}o{}", Self::convert_c(&chars[0].to_string()), Self::convert_x(&chars[1].to_string())),
            3 => {
                if chars[1] == 'ว' {
                    format!("{}ua{}", Self::convert_c(&chars[0].to_string()), Self::convert_x(&chars[2].to_string()))
                } else {
                    let first2: String = chars[0..2].iter().collect();
                    format!("{}o{}", Self::convert_c(&first2), Self::convert_x(&chars[1].to_string()))
                }
            }
            4 if chars[2] == 'ว' => {
                let first2: String = chars[0..2].iter().collect();
                format!("{}ua{}", Self::convert_c(&first2), Self::convert_x(&chars[3].to_string()))
            }
            _ => s,
        }
    }

    fn parse_input(input: &str) -> ThaiParts {
        let s = Self::word_to_phonemes(input);
        let mut consonant: Option<&str> = None;
        for &c in &TH_CONSONANTS {
            if s.starts_with(c) && consonant.is_none_or(|cur| cur.len() < c.len()) {
                consonant = Some(c);
            }
        }
        let mut idx = consonant.map_or(0, str::len);
        let mut diphthong: Option<&str> = None;
        for &d in &TH_DIPHTHONGS {
            if s[idx..].starts_with(d) && diphthong.is_none_or(|cur| cur.len() < d.len()) {
                diphthong = Some(d);
            }
        }
        idx += diphthong.map_or(0, str::len);
        let mut vowel: Option<&str> = None;
        for &v in &TH_VOWELS {
            if s[idx..].starts_with(v) && vowel.is_none_or(|cur| cur.len() < v.len()) {
                vowel = Some(v);
            }
        }
        let mut ending: Option<&str> = None;
        for &c in &TH_CONSONANTS {
            if s.ends_with(c) && ending.is_none_or(|cur| cur.len() < c.len()) {
                ending = Some(c);
            }
        }
        ThaiParts {
            consonant: consonant.map(String::from),
            diphthong: diphthong.map(String::from),
            vowel: vowel.map(String::from),
            ending_consonant: ending.map(String::from),
        }
    }
}

impl Phonemizer for ThaiVccvPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prev_neighbours: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let raw_lyric = note.phonetic_hint.as_deref().filter(|s| !s.is_empty()).unwrap_or(&note.lyric);
        let current_lyric = nfc(raw_lyric);

        let prev_th = Self::parse_input(prev_neighbour.map(|n| n.lyric.as_str()).unwrap_or(""));
        let note_th = Self::parse_input(&current_lyric);
        let mut tests: Vec<String> = Vec::new();

        if let (Some(c), None, Some(v)) = (&note_th.consonant, &note_th.diphthong, &note_th.vowel) {
            if let Some(oto) = self.check_oto(&[format!("{c}{v}")], note, ctx) {
                tests.push(oto.alias.clone());
            }
        } else if let (Some(c), Some(d), Some(v)) = (&note_th.consonant, &note_th.diphthong, &note_th.vowel) {
            if let Some(oto) = self.check_oto(&[format!("{c}{d}{v}")], note, ctx) {
                tests.push(oto.alias.clone());
            } else {
                if let Some(oto) = self.check_oto(&[format!("{c}{d}")], note, ctx) {
                    tests.push(oto.alias.clone());
                }
                if let Some(oto) = self.check_oto(&[format!("{d}{v}")], note, ctx) {
                    tests.push(oto.alias.clone());
                }
            }
        }

        if note_th.consonant.is_none() {
            if let Some(v) = &note_th.vowel {
                let after_ending = prev_th.ending_consonant.as_ref().map(|ec| format!("{ec}{v}"));
                let after_vowel = prev_th.vowel.as_ref().map(|pv| format!("{pv}{v}"));
                let hit = after_ending
                    .and_then(|alias| self.check_oto(&[alias], note, ctx))
                    .or_else(|| after_vowel.and_then(|alias| self.check_oto(&[alias], note, ctx)))
                    .or_else(|| self.check_oto(&[v.clone()], note, ctx));
                if let Some(oto) = hit {
                    tests.push(oto.alias.clone());
                }
            }
        }

        if let (Some(ec), Some(v)) = (&note_th.ending_consonant, &note_th.vowel) {
            if let Some(oto) = self.check_oto(&[format!("{v}{ec}")], note, ctx) {
                tests.push(oto.alias.clone());
            }
        } else if let (Some(nn), Some(v)) = (next_neighbour, &note_th.vowel) {
            let next_th = Self::parse_input(&nn.lyric);
            let nc = next_th.consonant.as_deref().unwrap_or("");
            if let Some(oto) = self.check_oto(&[format!("{v} {nc}")], note, ctx) {
                tests.push(oto.alias.clone());
            }
        }

        if prev_neighbour.is_none() && !tests.is_empty() {
            if let Some(oto) = self.check_oto(&[format!("-{}", tests[0])], note, ctx) {
                tests[0] = oto.alias.clone();
            }
        }

        if next_neighbour.is_none() && !tests.is_empty() {
            if note_th.ending_consonant.is_none() {
                let vowel = note_th.vowel.as_deref().unwrap_or("");
                if let Some(oto) = self.check_oto(&[format!("{vowel}-")], note, ctx) {
                    tests.push(oto.alias.clone());
                }
            } else if let Some(last) = tests.last().cloned() {
                if let Some(oto) = self.check_oto(&[format!("{last}-")], note, ctx) {
                    if let Some(slot) = tests.last_mut() {
                        *slot = oto.alias.clone();
                    }
                }
            }
        }

        if tests.is_empty() && self.check_oto(&[current_lyric.clone()], note, ctx).is_some() {
            tests.push(current_lyric);
        }

        let mut phonemes = Vec::new();
        if let Some(oto) = self.check_oto(&tests, note, ctx) {
            let note_duration: i32 = notes.iter().map(|n| n.duration).sum();
            for (i, t) in tests.iter().enumerate() {
                let mut position = 0;
                let mut vc_position = note_duration - 120;
                if let (Some(nn), true) = (next_neighbour, t.contains(' ')) {
                    let next_raw = nn.phonetic_hint.as_deref().filter(|s| !s.is_empty()).unwrap_or(&nn.lyric);
                    let next_lyric = nfc(next_raw);
                    let next_th = Self::parse_input(&next_lyric);
                    let mut next_check = next_th.vowel.clone().unwrap_or_default();
                    if let Some(c) = &next_th.consonant {
                        next_check = format!("{c}{}", next_th.vowel.as_deref().unwrap_or(""));
                    }
                    if let Some(d) = &next_th.diphthong {
                        next_check = format!(
                            "{}{d}{}",
                            next_th.consonant.as_deref().unwrap_or(""),
                            next_th.vowel.as_deref().unwrap_or("")
                        );
                    }
                    if let Some(singer) = &self.singer {
                        let na = attr_at(nn, 0);
                        let nt = nn.tone + na.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
                        let nc = na.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
                        if let Some(next_oto) = mapped_oto(singer, &next_check, nt, &nc) {
                            if oto.overlap > 0.0 {
                                vc_position = note_duration
                                    - ctx.ms_to_tick(next_oto.overlap)
                                    - ctx.ms_to_tick(next_oto.preutter);
                            }
                        }
                    }
                }
                if note_th.diphthong.is_none() || tests.len() <= 2 {
                    if i == 1 {
                        position = ((note_duration as f64 * 0.75) as i32).max(vc_position);
                    }
                } else if i == 1 {
                    position = ((note_duration as f64 * 0.1) as i32).min(60);
                } else if i == 2 {
                    position = ((note_duration as f64 * 0.75) as i32).max(vc_position);
                }
                phonemes.push(Phoneme::new(t.clone(), position));
            }
        }
        Ok(PhonemizerResult { phonemes })
    }
}

const TR_GLOTTAL: [&str; 2] = ["?", "q"];
const TR_VOWELS: [&str; 9] = ["a", "e", "ae", "eu", "i", "o", "oe", "u", "ue"];
const TR_SUSTAINED: [&str; 6] = ["Y", "L", "LY", "M", "N", "NG"];
const TR_CONSONANTS: [&str; 45] = [
    "9", "b", "c", "ch", "d", "f", "g", "h", "j", "k", "l", "m", "n", "ng", "p", "r", "rr", "r'",
    "s", "sh", "t", "v", "w", "y", "z", "by", "dy", "gy", "hy", "ky", "ly", "my", "ny", "py", "ry",
    "ty", "Y", "L", "LY", "M", "N", "NG", "-", "?", "q",
];

#[derive(Default, Clone)]
struct TrSegmented {
    lyric: String,
    start_c1: String,
    start_c2: String,
    vow: String,
    end_c1: String,
    end_c2: String,
    has_9_before_vow: bool,
}

impl TrSegmented {
    fn has_c_before(&self) -> bool {
        !self.start_c1.is_empty()
    }
    fn has_c_after(&self) -> bool {
        !self.end_c1.is_empty()
    }
}

#[derive(Default)]
pub struct TurkishCvvcPhonemizer {
    singer: Option<SingerRef>,
}

impl TurkishCvvcPhonemizer {
    fn check_oto(&self, inputs: &[String], note: &Note, ctx: &PhonemizerContext) -> Option<Arc<UOto>> {
        let singer = self.singer.as_ref()?;
        let attr = attr_at(note, 0);
        let color = attr.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        let shift = attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let alt = alt_suffix(attr.alternate.or_else(|| ctx.parent_alternate()));
        let mut otos = Vec::new();
        for test in inputs {
            if let Some(o) = mapped_oto(singer, &format!("{test}{alt}"), note.tone + shift, &color) {
                otos.push(o);
            } else if let Some(o) = mapped_oto(singer, test, note.tone + shift, &color) {
                otos.push(o);
            }
        }
        if otos.is_empty() {
            return None;
        }
        otos.iter().find(|o| o.is_color_match(&color)).cloned().or_else(|| otos.into_iter().next())
    }

    fn convert_oto_styled(lyric: &str) -> String {
        lyric
            .replace('ç', "ch")
            .replace('ş', "sh")
            .replace('ğ', "9")
            .replace('æ', "ae")
            .replace('E', "ae")
            .replace('ı', "eu")
            .replace('ö', "oe")
            .replace('ü', "ue")
    }

    fn segment(lyric: &str) -> TrSegmented {
        let lyric = Self::convert_oto_styled(lyric);
        let chars: Vec<char> = lyric.chars().collect();
        let mut ph = [String::new(), String::new(), String::new(), String::new(), String::new()];
        let mut has_9 = false;
        let mut ci = 0usize;
        let mut i: isize = 0;
        while i < 5 && ci < chars.len() {
            let two: String = if ci + 2 <= chars.len() { chars[ci..ci + 2].iter().collect() } else { String::new() };
            let one: String = chars[ci..ci + 1].iter().collect();
            if i < 2 && one == "9" {
                has_9 = true;
                ci += 1;
            } else if !two.is_empty() && TR_VOWELS.contains(&two.as_str()) {
                i = 2;
                ph[2] = two;
                ci += 2;
            } else if TR_VOWELS.contains(&one.as_str()) {
                i = 2;
                ph[2] = one;
                ci += 1;
            } else if !two.is_empty() && TR_CONSONANTS.contains(&two.as_str()) && i != 2 {
                ph[i as usize] = two;
                ci += 2;
            } else if TR_CONSONANTS.contains(&one.as_str()) && i != 2 {
                ph[i as usize] = one;
                ci += 1;
            } else {
                i -= 1;
                ci += 1;
            }
            i += 1;
        }
        TrSegmented {
            lyric,
            start_c1: ph[0].clone(),
            start_c2: ph[1].clone(),
            vow: ph[2].clone(),
            end_c1: ph[3].clone(),
            end_c2: ph[4].clone(),
            has_9_before_vow: has_9,
        }
    }

    fn get_note_start(cur: &TrSegmented, prev: &TrSegmented) -> Vec<String> {
        let ns = format!("{}{}{}", cur.start_c1, cur.start_c2, cur.vow);
        let no_prev = prev.start_c1.is_empty() && prev.vow.is_empty();
        let mut res = vec![format!("- {ns}"), ns.clone(), cur.lyric.clone()];
        if no_prev {
            return res;
        }
        if cur.start_c1.is_empty() {
            if prev.has_c_after() {
                let up = prev.end_c1.to_uppercase();
                if TR_SUSTAINED.contains(&up.as_str()) {
                    res[0] = format!("{up} {}", cur.vow);
                }
            } else if !prev.vow.is_empty() {
                res[0] = if cur.has_9_before_vow {
                    format!("{} 9{}", prev.vow, cur.vow)
                } else {
                    format!("{} {}", prev.vow, cur.vow)
                };
            }
            return res;
        }
        vec![ns, cur.lyric.clone()]
    }

    fn alt_consonant(c: &str, vow: &str) -> String {
        if matches!(vow, "e" | "i" | "ue" | "oe") {
            let y = if c.to_uppercase() == c { "Y" } else { "y" };
            let cand = format!("{c}{y}");
            if TR_CONSONANTS.contains(&cand.as_str()) {
                return cand;
            }
        }
        c.to_string()
    }

    /// Takes `cur` by value like the C# struct parameter: the "n" to "ng" change stays local.
    fn get_consonant_ending(mut cur: TrSegmented, has_next: bool, next: &TrSegmented) -> Vec<String> {
        let v_ = format!("{} ", cur.vow);
        if TR_GLOTTAL.contains(&cur.end_c1.as_str()) {
            return vec![format!("{v_}{}", cur.end_c1)];
        }
        if has_next {
            if !cur.end_c1.is_empty() && cur.end_c1 == next.start_c1 {
                return vec![format!("{v_}{}", Self::alt_consonant(&cur.end_c1, &cur.vow))];
            }
            if next.start_c1 == "g" || next.start_c1 == "k" {
                if cur.end_c1 == "n" {
                    cur.end_c1 = "ng".into();
                } else if cur.end_c1 == "N" {
                    cur.end_c1 = "NG".into();
                }
            }
        }
        if !cur.has_c_after() {
            if !has_next {
                return vec![format!("{v_}-")];
            } else if next.has_c_before() {
                return vec![format!("{v_}{}", Self::alt_consonant(&next.start_c1, &next.vow))];
            } else {
                return vec![String::new()];
            }
        }
        vec![format!("{v_}{}-", cur.end_c1), format!("{v_}{}", cur.end_c1)]
    }

    fn check_pchtk(c: &str) -> &'static str {
        if matches!(c, "p" | "ch" | "t" | "k") { "" } else { "-" }
    }
}

impl Phonemizer for TurkishCvvcPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prev_neighbours: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let current_lyric = nfc(&note.lyric);
        if let Some(stripped) = current_lyric.strip_prefix('.') {
            return Ok(PhonemizerResult { phonemes: vec![Phoneme::new(stripped, 0)] });
        }
        let ph_cur = Self::segment(&current_lyric);
        let ph_prev = prev_neighbour.map(|n| Self::segment(&nfc(&n.lyric))).unwrap_or_default();
        let ph_next = next_neighbour.map(|n| Self::segment(&nfc(&n.lyric))).unwrap_or_default();

        let ns_input = Self::get_note_start(&ph_cur, &ph_prev);
        let mut ne_input = Self::get_consonant_ending(ph_cur.clone(), next_neighbour.is_some(), &ph_next);
        let mut note_end_cc = String::new();
        if !ph_cur.end_c2.is_empty() {
            ne_input = vec![format!("{} {}{}", ph_cur.vow, ph_cur.end_c1, Self::check_pchtk(&ph_cur.end_c1))];
            note_end_cc = format!("{}{} -", ph_cur.end_c1, ph_cur.end_c2);
        }

        let note_start = self.check_oto(&ns_input, note, ctx).map(|o| o.alias.clone()).unwrap_or_default();
        let note_end = self.check_oto(&ne_input, note, ctx).map(|o| o.alias.clone()).unwrap_or_default();
        let note_end_cc = self.check_oto(&[note_end_cc], note, ctx).map(|o| o.alias.clone()).unwrap_or_default();

        if !note_start.is_empty() && note_end.is_empty() && note_end_cc.is_empty() {
            return Ok(PhonemizerResult { phonemes: vec![Phoneme::new(note_start, 0)] });
        }
        if !note_start.is_empty() && !note_end.is_empty() {
            let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
            let mut last_len = 120;
            let is_cv_coeff = if ph_cur.has_c_after() { 1.8 } else { 1.0 };
            let mut is_end_coeff = 2;
            if let Some(nn) = next_neighbour {
                is_end_coeff = 1;
                if let Some(singer) = &self.singer {
                    let a0 = attr_at(nn, 0);
                    let next_start = Self::get_note_start(&ph_next, &ph_cur);
                    if let Some(oto0) = mapped_oto(
                        singer,
                        &next_start[0],
                        note.tone + a0.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift()),
                        &a0.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color()),
                    ) {
                        last_len = if oto0.overlap < 0.0 {
                            ctx.ms_to_tick(oto0.preutter - oto0.overlap)
                        } else {
                            ctx.ms_to_tick(oto0.preutter)
                        };
                    }
                }
            }
            let a1 = attr_at(note, 1);
            let stretch1 = a1.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
            let mut vc_len = ((total_duration / (2 * is_end_coeff)) as f64)
                .min(last_len as f64 * is_cv_coeff * stretch1)
                .round_ties_even() as i32;
            if note_end_cc.is_empty() {
                return Ok(PhonemizerResult {
                    phonemes: vec![
                        Phoneme::new(note_start, 0),
                        Phoneme::new(note_end, total_duration - vc_len),
                    ],
                });
            }
            let mut cc_len_oto = 60;
            let a2 = attr_at(note, 2);
            if next_neighbour.is_some() {
                if let Some(singer) = &self.singer {
                    if let Some(oto1) = mapped_oto(
                        singer,
                        &note_end_cc,
                        note.tone + a2.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift()),
                        &a2.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color()),
                    ) {
                        cc_len_oto = if oto1.overlap < 0.0 {
                            ctx.ms_to_tick(oto1.preutter - oto1.overlap)
                        } else {
                            ctx.ms_to_tick(oto1.preutter)
                        };
                    }
                }
            }
            vc_len = ((total_duration / 3) as f64).min(cc_len_oto as f64 * stretch1).round_ties_even() as i32;
            let stretch2 = a2.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
            let cc_len = ((total_duration / 3) as f64).min(last_len as f64 * stretch2).round_ties_even() as i32;
            return Ok(PhonemizerResult {
                phonemes: vec![
                    Phoneme::new(note_start, 0),
                    Phoneme::new(note_end, total_duration - vc_len - cc_len),
                    Phoneme {
                        phoneme: note_end_cc,
                        position: total_duration - cc_len,
                        expressions: vec![PhonemeExpression { abbr: VOL.into(), value: 70.0 }],
                        ..Default::default()
                    },
                ],
            });
        }
        Ok(PhonemizerResult { phonemes: vec![Phoneme::new(current_lyric, 0)] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{run_groups_on, single_phoneme_notes, TestSinger};

    fn aliases(phonemizer: &mut dyn Phonemizer, singer_name: &str, otos: &[&str], lyrics: &[&str]) -> Vec<String> {
        let singer = TestSinger::temp(singer_name, otos);
        let groups = single_phoneme_notes(lyrics, &vec!["C4"; lyrics.len()], &vec![""; lyrics.len()]);
        run_groups_on(phonemizer, singer, &groups)
    }

    #[test]
    fn thai_script_lyrics_become_cv_vc_and_ending() {
        let otos = ["-ka", "ka", "a k", "a-"];

        let result = aliases(&mut ThaiVccvPhonemizer::default(), "th_vccv_script", &otos, &["กา", "กา"]);

        assert_eq!(result, ["-ka", "a k", "ka", "a-"]);
    }

    #[test]
    fn thai_vowel_only_note_after_an_open_note_uses_the_vowel_transition() {
        let otos = ["-ka", "a k", "ka", "aa", "a", "a-"];

        let result = aliases(&mut ThaiVccvPhonemizer::default(), "th_vccv_vowel", &otos, &["ka", "a"]);

        assert_eq!(result, ["-ka", "aa", "a-"]);
    }

    #[test]
    fn turkish_cvvc_links_notes_and_ends_on_the_final_consonant() {
        let otos = ["- ka", "ka", "a t", "ta", "a n-", "a n"];

        let result = aliases(&mut TurkishCvvcPhonemizer::default(), "tr_cvvc", &otos, &["ka", "tan"]);

        assert_eq!(result, ["- ka", "a t", "ta", "a n-"]);
    }

    #[test]
    fn turkish_dot_prefixed_lyric_is_used_as_is() {
        let result = aliases(&mut TurkishCvvcPhonemizer::default(), "tr_cvvc_dot", &["ka"], &[".ka"]);

        assert_eq!(result, ["ka"]);
    }
}
