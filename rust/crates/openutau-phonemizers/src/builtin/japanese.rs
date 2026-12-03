//! `JapaneseVCVPhonemizer`, `JapaneseCVVCPhonemizer` and `JapanesePresampPhonemizer`.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_classic::presamp::{Presamp, PresampPhoneme};
use openutau_core::api::{
    to_unicode_elements, Note, Phoneme, PhonemeExpression, Phonemizer, PhonemizerContext, PhonemizerResult,
};
use openutau_core::ustx::{abbr, SingerRef, UOto};
use regex::Regex;

use crate::base::{attr_at, candidate_otos, check_oto_until_hit, mapped_oto, resolve_attributes};
use crate::util::{first_char_string, last_char_string, nfc, round_to_i32, substring, utf16_len};

/// Builds `kana -> symbol` from `"symbol=kana,kana"` lines.
fn reverse_lookup(lines: &[&str]) -> HashMap<String, String> {
    let mut lookup = HashMap::new();
    for line in lines {
        let (symbol, kanas) = line.split_once('=').expect("table line has '='");
        for kana in kanas.split(',') {
            lookup.insert(kana.to_string(), symbol.to_string());
        }
    }
    lookup
}

/// Builds `symbol -> substitute` from `"a,b=c"` lines.
fn substitute_lookup(lines: &[&str]) -> HashMap<String, String> {
    let mut lookup = HashMap::new();
    for line in lines {
        let (originals, substitute) = line.split_once('=').expect("table line has '='");
        for original in originals.split(',') {
            lookup.insert(original.to_string(), substitute.to_string());
        }
    }
    lookup
}

static SUBSTITUTION: [&str; 13] =
    ["ty,ch,ts=t", "j,dy=d", "gy=g", "ky=k", "py=p", "ny=n", "ry=r", "my=m", "hy,f=h", "by,v=b", "dz=z", "l=r", "ly=l"];
static SUBSTITUTE_LOOKUP: Lazy<HashMap<String, String>> = Lazy::new(|| substitute_lookup(&SUBSTITUTION));

fn require_singer(singer: &Option<SingerRef>) -> anyhow::Result<&SingerRef> {
    singer.as_ref().ok_or_else(|| anyhow::anyhow!("no singer"))
}

fn alias_result(alias: impl Into<String>) -> PhonemizerResult {
    PhonemizerResult::simple(alias)
}

static VCV_VOWEL_LOOKUP: Lazy<HashMap<String, String>> = Lazy::new(|| {
    reverse_lookup(&[
        "a=ぁ,あ,か,が,さ,ざ,た,だ,な,は,ば,ぱ,ま,ゃ,や,ら,わ,ァ,ア,カ,ガ,サ,ザ,タ,ダ,ナ,ハ,バ,パ,マ,ャ,ヤ,ラ,ワ,a",
        "e=ぇ,え,け,げ,せ,ぜ,て,で,ね,へ,べ,ぺ,め,れ,ゑ,ェ,エ,ケ,ゲ,セ,ゼ,テ,デ,ネ,ヘ,ベ,ペ,メ,レ,ヱ,e",
        "i=ぃ,い,き,ぎ,し,じ,ち,ぢ,に,ひ,び,ぴ,み,り,ゐ,ィ,イ,キ,ギ,シ,ジ,チ,ヂ,ニ,ヒ,ビ,ピ,ミ,リ,ヰ,i",
        "o=ぉ,お,こ,ご,そ,ぞ,と,ど,の,ほ,ぼ,ぽ,も,ょ,よ,ろ,を,ォ,オ,コ,ゴ,ソ,ゾ,ト,ド,ノ,ホ,ボ,ポ,モ,ョ,ヨ,ロ,ヲ,o",
        "n=ん,n",
        "u=ぅ,う,く,ぐ,す,ず,つ,づ,ぬ,ふ,ぶ,ぷ,む,ゅ,ゆ,る,ゥ,ウ,ク,グ,ス,ズ,ツ,ヅ,ヌ,フ,ブ,プ,ム,ュ,ユ,ル,ヴ,u",
        "N=ン,ng",
    ])
});

#[derive(Default)]
pub struct JapaneseVcvPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for JapaneseVcvPhonemizer {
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
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let singer = require_singer(&self.singer)?;
        let note = &notes[0];
        let attr = attr_at(note, 0);
        let current_lyric = nfc(&note.lyric);

        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            if let Some(oto) = check_oto_until_hit(singer, &[nfc(hint)], note, &attr, ctx) {
                return Ok(alias_result(oto.alias.clone()));
            }
        }

        let mut tests = vec![format!("- {current_lyric}"), current_lyric.clone()];
        if let Some(prev) = prev_neighbour {
            let prev_lyric = match prev.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
                Some(hint) => nfc(hint),
                None => nfc(&prev.lyric),
            };
            let last_element = to_unicode_elements(&prev_lyric).pop().unwrap_or_default();
            if let Some(vowel) = VCV_VOWEL_LOOKUP.get(&last_element) {
                tests = vec![
                    format!("{vowel} {current_lyric}"),
                    format!("* {current_lyric}"),
                    current_lyric.clone(),
                    format!("- {current_lyric}"),
                ];
            }
        }
        let alias = check_oto_until_hit(singer, &tests, note, &attr, ctx).map(|o| o.alias.clone());
        Ok(alias_result(alias.unwrap_or(current_lyric)))
    }
}

const CVVC_PLAIN_VOWELS: [&str; 8] = ["あ", "い", "う", "え", "お", "を", "ん", "ン"];
const CVVC_NON_VOWELS: [&str; 40] = [
    "息", "吸", "R", "-", "k", "ky", "g", "gy", "s", "sh", "z", "j", "t", "ch", "ty", "ts", "d", "dy", "n", "ny", "h",
    "hy", "f", "b", "by", "p", "py", "m", "my", "y", "r", "4", "ry", "w", "v", "ng", "l", "・", "B", "H",
];

static CVVC_VOWEL_LOOKUP: Lazy<HashMap<String, String>> = Lazy::new(|| {
    reverse_lookup(&[
        "a=ぁ,あ,か,が,さ,ざ,た,だ,な,は,ば,ぱ,ま,ゃ,や,ら,わ,ァ,ア,カ,ガ,サ,ザ,タ,ダ,ナ,ハ,バ,パ,マ,ャ,ヤ,ラ,ワ",
        "e=ぇ,え,け,げ,せ,ぜ,て,で,ね,へ,べ,ぺ,め,れ,ゑ,ェ,エ,ケ,ゲ,セ,ゼ,テ,デ,ネ,ヘ,ベ,ペ,メ,レ,ヱ",
        "i=ぃ,い,き,ぎ,し,じ,ち,ぢ,に,ひ,び,ぴ,み,り,ゐ,ィ,イ,キ,ギ,シ,ジ,チ,ヂ,ニ,ヒ,ビ,ピ,ミ,リ,ヰ",
        "o=ぉ,お,こ,ご,そ,ぞ,と,ど,の,ほ,ぼ,ぽ,も,ょ,よ,ろ,を,ォ,オ,コ,ゴ,ソ,ゾ,ト,ド,ノ,ホ,ボ,ポ,モ,ョ,ヨ,ロ,ヲ",
        "n=ん",
        "u=ぅ,う,く,ぐ,す,ず,つ,づ,ぬ,ふ,ぶ,ぷ,む,ゅ,ゆ,る,ゥ,ウ,ク,グ,ス,ズ,ツ,ヅ,ヌ,フ,ブ,プ,ム,ュ,ユ,ル,ヴ",
        "N=ン",
        "・=・",
    ])
});

static CVVC_CONSONANT_LOOKUP: Lazy<HashMap<String, String>> = Lazy::new(|| {
    reverse_lookup(&[
        "ch=ち,ちぇ,ちゃ,ちゅ,ちょ",
        "gy=ぎ,ぎぇ,ぎゃ,ぎゅ,ぎょ",
        "ts=つ,つぁ,つぃ,つぇ,つぉ",
        "ty=てぃ,てぇ,てゃ,てゅ,てょ",
        "py=ぴ,ぴぇ,ぴゃ,ぴゅ,ぴょ",
        "ry=り,りぇ,りゃ,りゅ,りょ",
        "ly=リ,リェ,リャ,リュ,リョ",
        "ny=に,にぇ,にゃ,にゅ,にょ",
        "r=ら,る,るぃ,れ,ろ",
        "hy=ひ,ひぇ,ひゃ,ひゅ,ひょ",
        "dy=でぃ,でぇ,でゃ,でゅ,でょ",
        "by=び,びぇ,びゃ,びゅ,びょ",
        "b=ば,ぶ,ぶぃ,べ,ぼ",
        "d=だ,で,ど,どぃ,どぅ",
        "g=が,ぐ,ぐぃ,げ,ご",
        "f=ふ,ふぁ,ふぃ,ふぇ,ふぉ",
        "h=は,はぃ,へ,ほ,ほぅ",
        "k=か,く,くぃ,け,こ",
        "j=じ,じぇ,じゃ,じゅ,じょ,ぢ,ぢぇ,ぢゃ,ぢゅ,ぢょ",
        "m=ま,む,むぃ,め,も",
        "n=な,ぬ,ぬぃ,ね,の",
        "p=ぱ,ぷ,ぷぃ,ぺ,ぽ",
        "s=さ,す,すぃ,せ,そ",
        "sh=し,しぇ,しゃ,しゅ,しょ",
        "t=た,て,と,とぃ,とぅ",
        "v=ヴ,ヴぁ,ヴぃ,ヴぅ,ヴぇ,ヴぉ",
        "ky=き,きぇ,きゃ,きゅ,きょ",
        "w=うぃ,うぅ,うぇ,うぉ,わ,ゐ,ゑ,を,ヰ,ヱ",
        "y=いぃ,いぇ,や,ゆ,よ",
        "z=ざ,ず,ずぃ,ぜ,ぞ",
        "dz=づ,づぃ",
        "my=み,みぇ,みゃ,みゅ,みょ",
        "ng=ガ,ギ,グ,ゲ,ゴ,ギェ,ギャ,ギュ,ギョ,カ゜,キ゜,ク゜,ケ゜,コ゜,キ゜ェ,キ゜ャ,キ゜ュ,キ゜ョ",
        "l=ラ,ル,レ,ロ",
        "・=・あ,・い,・う,・え,・お,・ん,・を,・ン",
    ])
});

#[derive(Default)]
pub struct JapaneseCvvcPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for JapaneseCvvcPhonemizer {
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
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let singer = require_singer(&self.singer)?;
        let note = &notes[0];
        let hint = note.phonetic_hint.as_deref().filter(|h| !h.is_empty());
        let original_lyric = nfc(hint.unwrap_or(&note.lyric));
        let cf_lyric = format!("* {original_lyric}");
        let attr0 = attr_at(note, 0);
        let attr1 = attr_at(note, 1);
        let check = |tests: &[String]| check_oto_until_hit(singer, tests, note, &attr0, ctx).map(|o| o.alias.clone());

        let mut current_lyric = original_lyric.clone();
        if hint.is_some() {
            if let Some(alias) = check(&[original_lyric.clone()]) {
                current_lyric = alias;
            }
        } else if let Some(prev) = prev_neighbour {
            let lyric = original_lyric.as_str();
            if CVVC_PLAIN_VOWELS.contains(&lyric) || CVVC_NON_VOWELS.contains(&lyric) {
                let prev_lyric = nfc(prev.phonetic_hint.as_deref().filter(|h| !h.is_empty()).unwrap_or(&prev.lyric));
                if let Some(vowel) = CVVC_VOWEL_LOOKUP.get(&last_char_string(&prev_lyric)) {
                    if let Some(alias) = check(&[format!("{vowel} {lyric}"), cf_lyric.clone(), original_lyric.clone()]) {
                        current_lyric = alias;
                    }
                }
            } else if let Some(alias) = check(&[cf_lyric.clone(), original_lyric.clone()]) {
                current_lyric = alias;
            }
        } else if let Some(alias) = check(&[format!("- {original_lyric}"), original_lyric.clone()]) {
            current_lyric = alias;
        }

        let Some(next) = next_neighbour.filter(|n| n.phonetic_hint.as_deref().unwrap_or("").is_empty()) else {
            return Ok(alias_result(current_lyric));
        };
        let next_lyric = nfc(&next.lyric);
        if utf16_len(&next_lyric) == 1 && CVVC_PLAIN_VOWELS.contains(&next_lyric.as_str()) {
            return Ok(alias_result(current_lyric));
        }

        let vowel = CVVC_VOWEL_LOOKUP.get(&last_char_string(&original_lyric)).cloned().unwrap_or_default();
        let consonant = CVVC_CONSONANT_LOOKUP.get(&first_char_string(&next_lyric)).or_else(|| {
            (utf16_len(&next_lyric) >= 2).then(|| CVVC_CONSONANT_LOOKUP.get(&substring(&next_lyric, 0, 2))).flatten()
        });
        let Some(consonant) = consonant.filter(|c| !c.is_empty()) else {
            return Ok(alias_result(current_lyric));
        };

        let substitute = SUBSTITUTE_LOOKUP.get(consonant).map(|s| format!("{vowel} {s}")).unwrap_or_default();
        let vc_tests = [format!("{vowel} {consonant}"), substitute];
        let resolved1 = resolve_attributes(&attr1, ctx);
        let vc_otos = candidate_otos(singer, &vc_tests, note.tone + resolved1.shift, &resolved1.color, resolved1.alt);
        let Some(vc_oto) = vc_otos.iter().find(|o| o.is_color_match(&resolved1.color)) else {
            return Ok(alias_result(current_lyric));
        };

        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let next_attr = attr_at(next, 0);
        let next_resolved = resolve_attributes(&next_attr, ctx);
        let mut vc_length = 120;
        if let Some(oto) = mapped_oto(singer, &next_lyric, next.tone + next_resolved.shift, &next_resolved.color) {
            let length_ms = if oto.overlap < 0.0 { oto.preutter - oto.overlap } else { oto.preutter };
            vc_length = ctx.ms_to_tick(length_ms);
        }
        let stretch = next_attr.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
        let vc_length = round_to_i32(f64::min((total_duration / 2) as f64, vc_length as f64 * stretch));

        Ok(PhonemizerResult {
            phonemes: vec![
                Phoneme::new(current_lyric, 0),
                Phoneme::new(vc_oto.alias.clone(), total_duration - vc_length),
            ],
        })
    }
}

#[derive(Default)]
pub struct JapanesePresampPhonemizer {
    singer: Option<SingerRef>,
    /// Read for the first singer only, as in C# without its presamp.ini watcher.
    presamp: Option<Presamp>,
}

static SMALL_KANA_TAIL: Lazy<Regex> = Lazy::new(|| Regex::new(".+([ぁぃぅぇぉゃゅょ])").expect("valid regex"));
static UPPER_VOWEL: Lazy<Regex> = Lazy::new(|| Regex::new("[あいうえおんン]").expect("valid regex"));

/// C# builds these patterns by concatenating the voicebank's pad strings.
fn is_match(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).is_ok_and(|r| r.is_match(text))
}

/// `checkOtoUntilHit(input, note, index, out oto, out colorIndex)`: the pre-consonant (2) and VC (1)
/// phonemes are only used when their voice color matches.
fn check_oto_with_color_index(
    singer: &SingerRef,
    tests: &[String],
    note: &Note,
    index: i32,
    ctx: &PhonemizerContext,
) -> Option<(Arc<UOto>, Option<usize>)> {
    let attr = attr_at(note, index);
    let attr0 = attr_at(note, 0);
    let color = attr.voice_color.or(attr0.voice_color).unwrap_or_else(|| ctx.parent_voice_color());
    let shift = attr.tone_shift.or(attr0.tone_shift).unwrap_or_else(|| ctx.parent_tone_shift());
    let alt = attr.alternate.or_else(|| ctx.parent_alternate());
    let otos = candidate_otos(singer, tests, note.tone + shift, &color, alt);
    if let Some(oto) = otos.iter().find(|o| o.is_color_match(&color)) {
        let color_index = ctx.exp_table.get(abbr::CLR).and_then(|d| d.option_list().iter().position(|o| *o == color));
        return Some((oto.clone(), color_index));
    }
    match otos.first() {
        Some(oto) if index != 1 && index != 2 => Some((oto.clone(), None)),
        _ => None,
    }
}

impl JapanesePresampPhonemizer {
    fn lyric_of(presamp: &Presamp, note: &Note) -> String {
        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            return nfc(hint);
        }
        let mut lyric = nfc(&note.lyric);
        for (from, to) in &presamp.replace {
            if *from == lyric {
                lyric = to.clone();
            }
        }
        lyric
    }

    fn alias_of(presamp: &Presamp, lyric: &str) -> String {
        let [_, alias, _] = presamp.parse_alias(lyric);
        if alias != "・" && alias.contains('・') {
            alias.replace('・', "")
        } else {
            alias
        }
    }

    fn phoneme_of<'a>(presamp: &'a Presamp, alias: &str) -> Option<&'a PresampPhoneme> {
        presamp.phoneme_list.get(alias).or_else(|| {
            let small_kana = SMALL_KANA_TAIL.captures(alias)?.get(1)?.as_str();
            presamp.phoneme_list.get(small_kana)
        })
    }
}

impl Phonemizer for JapanesePresampPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let same = match (&self.singer, &singer) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(());
        }
        self.singer = singer;
        if let Some(singer) = &self.singer {
            if self.presamp.is_none() {
                let mut presamp = Presamp::new();
                presamp.read_presamp_ini(std::path::Path::new(&singer.location()), singer.text_file_encoding().encoding());
                self.presamp = Some(presamp);
            }
        }
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let singer = require_singer(&self.singer)?;
        let presamp = self.presamp.as_ref().ok_or_else(|| anyhow::anyhow!("presamp not loaded"))?;
        let note = &notes[0];
        let has_hint = note.phonetic_hint.as_deref().is_some_and(|h| !h.is_empty());
        let attr0 = attr_at(note, 0);
        let check = |tests: &[String], note: &Note| -> Option<Arc<UOto>> {
            check_oto_until_hit(singer, tests, note, &attr_at(note, 0), ctx)
        };

        let mut result: Vec<Phoneme> = Vec::new();
        let mut pre_c_flag = false;
        let mut current_lyric = Self::lyric_of(presamp, note);
        let current_alias = Self::alias_of(presamp, &current_lyric);
        let vcvpad = presamp.alias_rules.vcvpad.clone();
        let vcpad = presamp.alias_rules.vcpad.clone();
        let initial = format!("-{vcvpad}{current_lyric}");
        let cf_lyric = format!("*{vcpad}{current_lyric}");
        let vowel_upper = UPPER_VOWEL.find(&current_lyric).map(|m| m.as_str().to_string()).unwrap_or_default();
        let glottal_cv_tests = |vowel_upper: &str, lyric: &str| -> Vec<String> {
            vec![
                format!("・{vcpad}{vowel_upper}"),
                format!("・{vowel_upper}"),
                format!("{vowel_upper}・"),
                format!("-{vcvpad}{vowel_upper}・"),
                format!("-{vcvpad}{vowel_upper}"),
                initial.clone(),
                lyric.to_string(),
                vowel_upper.to_string(),
            ]
        };
        let vc_glottal_stop = format!("[aiueonN]{vcpad}・$");

        if has_hint {
            if let Some(oto) = check(&[current_lyric.clone()], note) {
                current_lyric = oto.alias.clone();
            }
        } else if let Some(prev_note) = prev_neighbour {
            let prev_lyric = Self::lyric_of(presamp, prev_note);
            let prev_alias = Self::alias_of(presamp, &prev_lyric);
            if prev_lyric == "・" || is_match(&vc_glottal_stop, &prev_lyric) {
                if let Some(oto) = check(&glottal_cv_tests(&vowel_upper, &current_lyric), note) {
                    current_lyric = oto.alias.clone();
                }
            } else if prev_lyric.contains('っ') {
                if let Some(oto) = check(&[current_lyric.clone(), initial.clone()], note) {
                    current_lyric = oto.alias.clone();
                }
            } else if let Some(prev_phoneme) = Self::phoneme_of(presamp, &prev_alias) {
                if current_lyric.contains('・') {
                    let mut tests = Vec::new();
                    if is_match(&vc_glottal_stop, &current_lyric) {
                        tests = vec![current_lyric.clone()];
                        if let Some(oto) = check(&tests, note) {
                            return Ok(alias_result(oto.alias.clone()));
                        }
                    } else if current_lyric == "・" && prev_phoneme.has_vowel() {
                        tests = vec![format!("{}{vcpad}{current_lyric}", prev_phoneme.vowel), current_lyric.clone()];
                        if let Some(oto) = check(&tests, note) {
                            return Ok(alias_result(oto.alias.clone()));
                        }
                    } else if prev_phoneme.has_vowel() {
                        let vowel = &prev_phoneme.vowel;
                        tests.push(format!("{vowel}{vcvpad}{current_lyric}"));
                        tests.push(format!("{vowel}{vcvpad}{vowel_upper}・"));
                        tests.push(format!("{vowel}{vcvpad}・{vowel_upper}"));
                    }
                    tests.extend(glottal_cv_tests(&vowel_upper, &current_lyric));
                    if let Some(oto) = check(&tests, note) {
                        current_lyric = oto.alias.clone();
                    }
                } else if Self::phoneme_of(presamp, &current_lyric).is_some_and(|p| p.is_priority) {
                    if let Some(oto) = check(&[current_lyric.clone(), initial.clone()], note) {
                        current_lyric = oto.alias.clone();
                    }
                } else if prev_phoneme.has_vowel() {
                    let prev_vowel = &prev_phoneme.vowel;
                    match next_neighbour {
                        Some(next_note) if current_lyric == "っ" => {
                            let next_alias = Self::alias_of(presamp, &Self::lyric_of(presamp, next_note));
                            let mut tests = vec![
                                format!("{prev_vowel}{vcvpad}{current_lyric}"),
                                format!("{prev_vowel}{vcpad}{current_lyric}"),
                                current_lyric.clone(),
                            ];
                            if let Some(next_phoneme) =
                                Self::phoneme_of(presamp, &next_alias).filter(|p| p.has_consonant())
                            {
                                tests.insert(2, format!("{prev_vowel}{vcpad}{}", next_phoneme.consonant));
                            }
                            if let Some(oto) = check(&tests, note) {
                                return Ok(alias_result(oto.alias.clone()));
                            }
                        }
                        _ => {
                            let tests = vec![
                                format!("{prev_vowel}{vcvpad}{current_lyric}"),
                                format!("{prev_vowel}{vcpad}{current_lyric}"),
                                cf_lyric.clone(),
                                current_lyric.clone(),
                            ];
                            if let Some(oto) = check(&tests, note) {
                                current_lyric = oto.alias.clone();
                            }
                        }
                    }
                } else if let Some(oto) = check(&[current_lyric.clone(), initial.clone()], note) {
                    current_lyric = oto.alias.clone();
                }
            } else {
                pre_c_flag = true;
                if let Some(oto) = check(&[initial.clone(), current_lyric.clone()], note) {
                    current_lyric = oto.alias.clone();
                }
            }
        } else {
            pre_c_flag = true;
            let tests = if current_lyric.contains('・') {
                vec![
                    format!("-{vcvpad}{vowel_upper}・"),
                    format!("・{vcpad}{vowel_upper}"),
                    format!("{vowel_upper}・"),
                    format!("・{vowel_upper}"),
                    format!("-{vcvpad}{vowel_upper}"),
                    initial.clone(),
                    current_lyric.clone(),
                ]
            } else {
                vec![initial.clone(), current_lyric.clone()]
            };
            if let Some(oto) = check(&tests, note) {
                current_lyric = oto.alias.clone();
            }
        }
        result.push(Phoneme { phoneme: current_lyric.clone(), index: Some(0), ..Default::default() });

        let pre_consonant = Self::phoneme_of(presamp, &current_alias)
            .filter(|p| p.has_consonant() && !presamp.priorities.contains(&p.consonant));
        if let (false, true, false, Some(phoneme)) = (has_hint, pre_c_flag, current_lyric.contains(vcvpad.as_str()), pre_consonant) {
            let c_test = [format!("-{vcvpad}{}", phoneme.consonant)];
            if let Some((c_oto, color)) = check_oto_with_color_index(singer, &c_test, note, 2, ctx) {
                if let Some(oto) = check(&[current_lyric.clone()], note) {
                    let last = &notes[notes.len() - 1];
                    let end_tick = last.position + last.duration;
                    let stretch = attr0.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
                    let mut c_length =
                        f64::max(30.0, -ctx.time_axis.ms_to_tick_at(-oto.preutter, end_tick) as f64 * stretch);
                    if let Some(prev_note) = prev_neighbour {
                        c_length = f64::min((prev_note.duration / 2) as f64, c_length);
                    } else if let Some(prev_note) = prev {
                        c_length = f64::min((note.position - prev_note.position - prev_note.duration) as f64, c_length);
                    }
                    let mut expressions = Vec::new();
                    if let Some(color) = color {
                        expressions.push(PhonemeExpression { abbr: abbr::CLR.to_string(), value: color as f32 });
                    }
                    if presamp.c_flags == "p0" {
                        expressions.push(PhonemeExpression { abbr: abbr::NORM.to_string(), value: 0.0 });
                    }
                    result.insert(
                        0,
                        Phoneme {
                            phoneme: c_oto.alias.clone(),
                            position: round_to_i32(-c_length),
                            index: Some(2),
                            expressions,
                            ..Default::default()
                        },
                    );
                }
            }
        }

        let Some(next_note) = next_neighbour.filter(|n| n.phonetic_hint.as_deref().unwrap_or("").is_empty()) else {
            return Ok(PhonemizerResult { phonemes: result });
        };
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        if ctx.time_axis.tick_pos_to_ms_pos(total_duration as f64) < 100.0 && !presamp.must_vc {
            return Ok(PhonemizerResult { phonemes: result });
        }
        let next_lyric = Self::lyric_of(presamp, next_note);
        let next_alias = Self::alias_of(presamp, &next_lyric);
        let Some(current_phoneme) = Self::phoneme_of(presamp, &current_alias).filter(|p| p.has_vowel()) else {
            return Ok(PhonemizerResult { phonemes: result });
        };
        let vowel = &current_phoneme.vowel;
        if is_match(&format!("[aiueonN]{vcvpad}"), &next_lyric) || is_match(&format!("[aiueonN]{vcpad}"), &next_lyric) {
            return Ok(PhonemizerResult { phonemes: result });
        }

        let (vc_phoneme, vc_color_index) = if next_lyric.contains('・') {
            if next_lyric == "・" {
                return Ok(PhonemizerResult { phonemes: result });
            }
            let next_vowel_upper = UPPER_VOWEL.find(&next_lyric).map(|m| m.as_str().to_string()).unwrap_or_default();
            let mut tests = vec![
                format!("{vowel}{vcvpad}{next_lyric}"),
                format!("{vowel}{vcvpad}{next_vowel_upper}・"),
                format!("{vowel}{vcvpad}・{next_vowel_upper}"),
            ];
            tests.extend(glottal_cv_tests(&next_vowel_upper, &next_lyric));
            if check(&tests, next_note).is_some_and(|o| o.alias.contains(&format!("{vowel}{vcvpad}"))) {
                return Ok(PhonemizerResult { phonemes: result });
            }
            match check_oto_with_color_index(singer, &[format!("{vowel}{vcpad}・")], note, 1, ctx) {
                Some((oto, color)) => (oto.alias.clone(), color),
                None => return Ok(PhonemizerResult { phonemes: result }),
            }
        } else {
            let Some(next_phoneme) = Self::phoneme_of(presamp, &next_alias).filter(|p| p.has_consonant()) else {
                return Ok(PhonemizerResult { phonemes: result });
            };
            let consonant = &next_phoneme.consonant;
            if !next_phoneme.is_priority {
                let tests =
                    [format!("{vowel}{vcvpad}{next_alias}"), format!("{vowel}{vcpad}{next_alias}"), next_alias.clone()];
                let next_is_vcv = check(&tests, next_note).is_some_and(|o| {
                    is_match(&format!("[aiueonN]{vcvpad}"), &o.alias) || is_match(&format!("[aiueonN]{vcpad}"), &o.alias)
                });
                if next_is_vcv {
                    return Ok(PhonemizerResult { phonemes: result });
                }
            }
            let mut vc_tests = vec![format!("{vowel}{vcpad}{consonant}")];
            if let Some(substitute) = SUBSTITUTE_LOOKUP.get(consonant) {
                vc_tests.push(format!("{vowel}{vcpad}{substitute}"));
            }
            match check_oto_with_color_index(singer, &vc_tests, note, 1, ctx) {
                Some((oto, color)) => (oto.alias.clone(), color),
                None => return Ok(PhonemizerResult { phonemes: result }),
            }
        };

        if !vc_phoneme.is_empty() {
            let last = &notes[notes.len() - 1];
            let end_tick = last.position + last.duration;
            let next_attr = attr_at(next_note, 0);
            let next_resolved = resolve_attributes(&next_attr, ctx);
            let mut vc_length = 120;
            if let Some(next_oto) = mapped_oto(singer, &next_lyric, next_note.tone + next_resolved.shift, &next_resolved.color) {
                let length_ms =
                    if next_oto.overlap < 0.0 { next_oto.preutter - next_oto.overlap } else { next_oto.preutter };
                vc_length = -ctx.time_axis.ms_to_tick_at(-length_ms, end_tick);
            }
            let stretch = next_attr.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
            let vc_length =
                round_to_i32(f64::min((total_duration / 2) as f64, f64::max(30.0, vc_length as f64 * stretch)));
            let mut expressions = Vec::new();
            if let Some(color) = vc_color_index {
                expressions.push(PhonemeExpression { abbr: abbr::CLR.to_string(), value: color as f32 });
            }
            result.push(Phoneme {
                phoneme: vc_phoneme,
                position: total_duration - vc_length,
                index: Some(1),
                expressions,
                ..Default::default()
            });
        }
        Ok(PhonemizerResult { phonemes: result })
    }
}
