//! `ChineseCVVMonophonePhonemizer` and `ChineseCVVCPhonemizer`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;
use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use regex::Regex;

use super::english::load_yaml_g2ps;
use crate::base::chinese::{romanize, RomanizingPhonemizer};
use crate::base::phoneme_based::{parse_vowel_fallbacks, AliasStyle, PhonemeBased, PhonemeBasedPhonemizer};
use crate::base::{attr_at, mapped_oto, resolve_attributes};
use crate::g2p::{G2p, G2pRef};
use crate::util::{read_lines, round_to_i32, substring, substring_from, to_lower_invariant, utf16_len};

static CVV_CONSONANTS: Lazy<HashSet<&'static str>> =
    Lazy::new(|| "b,p,m,f,d,t,n,l,g,k,h,j,q,x,z,c,s,zh,ch,sh,r,y,w".split(',').collect());

static CVV_VOWELS: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    "ai=_ai,uai=_uai,an=_an,ian=_en2,uan=_an,van=_en2,ang=_ang,iang=_ang,uang=_ang,ao=_ao,iao=_ao,ou=_ou,iu=_ou,\
     ong=_ong,iong=_ong,ei=_ei,ui=_ei,uei=_ei,en=_en,un=_un,uen=_un,eng=_eng,in=_in,ing=_ing,vn=_vn"
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .collect()
});

/// `ChineseCVVG2p`: splits "duang" into "duang" + "_ang" for the tail sound.
pub struct ChineseCvvG2p;

impl G2p for ChineseCvvG2p {
    fn is_valid_symbol(&self, _symbol: &str) -> bool {
        true
    }

    fn is_vowel(&self, phoneme: &str) -> bool {
        !phoneme.starts_with('_')
    }

    fn is_glide(&self, _phoneme: &str) -> bool {
        false
    }

    fn query(&self, lyric: &str) -> Option<Vec<String>> {
        let length = utf16_len(lyric);
        let (consonant, mut vowel) = if length > 2 && CVV_CONSONANTS.contains(substring(lyric, 0, 2).as_str()) {
            (substring(lyric, 0, 2), substring_from(lyric, 2))
        } else if length > 1 && CVV_CONSONANTS.contains(substring(lyric, 0, 1).as_str()) {
            (substring(lyric, 0, 1), substring_from(lyric, 1))
        } else {
            (String::new(), lyric.to_string())
        };
        let is_jqxy = matches!(consonant.as_str(), "j" | "q" | "x" | "y");
        if (vowel == "un" || vowel == "uan") && is_jqxy {
            vowel = format!("v{}", &vowel[1..]);
        }
        if vowel == "an" && consonant == "y" {
            vowel = "ian".to_string();
        }
        match CVV_VOWELS.get(vowel.as_str()) {
            Some(tail) => Some(vec![lyric.to_string(), tail.to_string()]),
            None => Some(vec![lyric.to_string()]),
        }
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        Some(hint.split(separator).map(String::from).collect())
    }
}

#[derive(Default)]
pub struct ChineseCvv;

impl PhonemeBased for ChineseCvv {
    const STYLE: AliasStyle = AliasStyle::Monophone;

    fn load_g2p(&self, singer: Option<&SingerRef>, ctx: &PhonemizerContext) -> G2pRef {
        load_yaml_g2ps("zhcvv.yaml", None, singer, ctx, std::sync::Arc::new(ChineseCvvG2p))
    }

    fn load_vowel_fallbacks(&self) -> HashMap<String, Vec<String>> {
        parse_vowel_fallbacks("_un=_en;_uai=_ai")
    }
}

pub fn chinese_cvv_phonemizer() -> RomanizingPhonemizer<PhonemeBasedPhonemizer<ChineseCvv>> {
    let mut phonemizer = PhonemeBasedPhonemizer::new(ChineseCvv);
    phonemizer.consonant_length = 120;
    RomanizingPhonemizer::new(phonemizer, romanize)
}

/// The presamp.ini tables `ChineseCVVCPhonemizer` reads with `Ini.ReadBlocks`.
#[derive(Default)]
struct CvvcTables {
    vowels: HashMap<String, String>,
    consonants: HashMap<String, String>,
    replace: IndexMap<String, String>,
}

/// `Ini.ReadBlocks`; `None` when text precedes the first header, where C# throws.
fn read_ini_blocks(text: &str) -> Option<Vec<(String, Vec<String>)>> {
    static HEADER: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\w+\]").expect("valid regex"));
    let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
    for line in read_lines(text).into_iter().map(str::trim).filter(|l| !l.is_empty()) {
        if HEADER.is_match(line) {
            blocks.push((line.to_string(), Vec::new()));
        } else {
            blocks.last_mut()?.1.push(line.to_string());
        }
    }
    Some(blocks)
}

impl CvvcTables {
    /// Fills the tables in file order and stops at the first missing block or malformed replace
    /// line, keeping what was read, as the C# reader does when it throws.
    fn read(singer: &SingerRef) -> CvvcTables {
        let mut tables = CvvcTables::default();
        let path = Path::new(&singer.location()).join("presamp.ini");
        let Ok(bytes) = std::fs::read(&path) else {
            log::error!("failed to load presamp.ini");
            return tables;
        };
        let text = match encoding_rs::Encoding::for_bom(&bytes) {
            Some((encoding, _)) => encoding.decode(&bytes).0.into_owned(),
            None => singer.text_file_encoding().encoding().decode(&bytes).0.into_owned(),
        };
        let Some(blocks) = read_ini_blocks(&text) else {
            return tables;
        };
        let block = |header: &str| blocks.iter().find(|(h, _)| h == header).map(|(_, lines)| lines);

        let Some(vowel_lines) = block("[VOWEL]") else {
            return tables;
        };
        for line in vowel_lines {
            let parts: Vec<&str> = line.split('=').collect();
            if parts.len() >= 3 {
                for sound in parts[2].split(',') {
                    tables.vowels.insert(sound.to_string(), parts[0].to_string());
                }
            }
        }
        let Some(consonant_lines) = block("[CONSONANT]") else {
            return tables;
        };
        for line in consonant_lines {
            let parts: Vec<&str> = line.split('=').collect();
            if parts.len() >= 3 {
                for sound in parts[1].split(',') {
                    tables.consonants.insert(sound.to_string(), parts[0].to_string());
                }
            }
        }
        let Some(replace_lines) = block("[REPLACE]") else {
            return tables;
        };
        for line in replace_lines {
            let parts: Vec<&str> = line.split('=').collect();
            let Some(to) = parts.get(1) else {
                return tables;
            };
            tables.replace.insert(parts[0].to_string(), to.to_string());
        }
        tables
    }
}

#[derive(Default)]
pub struct ChineseCvvc {
    singer: Option<SingerRef>,
    tables: CvvcTables,
}

pub type ChineseCvvcPhonemizer = RomanizingPhonemizer<ChineseCvvc>;

impl Default for ChineseCvvcPhonemizer {
    fn default() -> Self {
        RomanizingPhonemizer::new(ChineseCvvc::default(), romanize)
    }
}

impl Phonemizer for ChineseCvvc {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let same = match (&self.singer, &singer) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(());
        }
        self.tables = singer.as_ref().map(CvvcTables::read).unwrap_or_default();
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
        let singer = self.singer.as_ref().ok_or_else(|| anyhow::anyhow!("no singer"))?;
        let tables = &self.tables;
        let note = &notes[0];
        let mut lyric = note.lyric.clone();
        for (from, to) in &tables.replace {
            if *from == lyric {
                lyric = to.clone();
            }
        }
        let consonant = tables.consonants.get(&lyric).cloned().unwrap_or_else(|| lyric.clone());
        let prev_vowel = prev_neighbour.and_then(|p| tables.vowels.get(&p.lyric)).cloned().unwrap_or_else(|| "-".into());

        let a0 = resolve_attributes(&attr_at(note, 0), ctx);
        let attr1 = attr_at(note, 1);
        let a1 = resolve_attributes(&attr1, ctx);
        let a2 = resolve_attributes(&attr_at(note, 2), ctx);
        let tone = note.tone;
        let oto_at = |alias: &str, tone: i32, attrs: &crate::base::ResolvedAttributes| {
            mapped_oto(singer, alias, tone + attrs.shift, &attrs.color).map(|o| o.alias.clone())
        };

        if lyric == "-" || to_lower_invariant(&lyric) == "r" {
            let alias = format!("{prev_vowel} R");
            return Ok(PhonemizerResult::simple(oto_at(&alias, tone, &a0).unwrap_or(alias)));
        }
        let curr_vowel = tables.vowels.get(&lyric).cloned().unwrap_or_else(|| lyric.clone());
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let ending_position = total_duration - (total_duration / 6).min(60);
        let ending = |alias: String| Phoneme::new(alias, ending_position);

        if let Some(vcv) = oto_at(&format!("{prev_vowel} {lyric}"), tone, &a0) {
            if next_neighbour.is_none() {
                if let Some(end) = oto_at(&format!("{curr_vowel} R"), tone, &a1) {
                    return Ok(PhonemizerResult { phonemes: vec![Phoneme::new(vcv, 0), ending(end)] });
                }
            }
            return Ok(PhonemizerResult::simple(vcv));
        }

        let last = &notes[notes.len() - 1];
        let end_tick = last.position + last.duration;
        let mut vc_len = 120;
        let cv_oto = mapped_oto(singer, &lyric, tone + a1.shift, &a1.color);
        if let Some(cv) = &cv_oto {
            vc_len = -ctx.time_axis.ms_to_tick_at(-cv.preutter, end_tick);
            if cv.overlap == 0.0 && vc_len < 120 {
                vc_len = 120.min(vc_len * 2);
            }
            if cv.overlap < 0.0 {
                vc_len = -ctx.time_axis.ms_to_tick_at(-(cv.preutter - cv.overlap), end_tick);
            }
        }
        let cv_oto_simple = oto_at(&lyric, tone, &a0);
        if let Some(alias) = &cv_oto_simple {
            lyric = alias.clone();
        }
        let cv_alias = cv_oto.map(|o| o.alias.clone()).unwrap_or_else(|| lyric.clone());

        let mut vc_phoneme = format!("{prev_vowel} {consonant}");
        let stretch = attr1.consonant_stretch_ratio.unwrap_or_else(|| ctx.parent_consonant_stretch_ratio());
        let stretched = f64::max(30.0, vc_len as f64 * stretch);
        if let Some(prev) = prev_neighbour {
            if let Some(alias) = oto_at(&vc_phoneme, prev.tone, &a0) {
                vc_phoneme = alias;
            }
            let prev_duration = note.position - prev.position;
            vc_len = round_to_i32(f64::min(prev_duration as f64 / 1.5, stretched));
        } else {
            if let Some(alias) = oto_at(&vc_phoneme, tone, &a0) {
                vc_phoneme = alias;
            }
            vc_len = round_to_i32(f64::min((vc_len * 2) as f64, stretched));
        }

        if next_neighbour.is_none() {
            if let Some(vcv) = oto_at(&format!("{prev_vowel} {lyric}"), tone, &a0) {
                if let Some(end) = oto_at(&format!("{curr_vowel} R"), tone, &a1) {
                    return Ok(PhonemizerResult { phonemes: vec![Phoneme::new(vcv, 0), ending(end)] });
                }
            } else {
                let vc_tone = prev_neighbour.map_or(tone, |p| p.tone);
                if let Some(alias) = oto_at(&vc_phoneme, vc_tone, &a0) {
                    vc_phoneme = alias;
                    if let Some(end) = oto_at(&format!("{curr_vowel} R"), tone, &a2) {
                        return Ok(PhonemizerResult {
                            phonemes: vec![Phoneme::new(vc_phoneme, -vc_len), Phoneme::new(cv_alias, 0), ending(end)],
                        });
                    }
                }
                if let Some(end) = oto_at(&format!("{curr_vowel} R"), tone, &a1) {
                    let base = cv_oto_simple.clone().unwrap_or_else(|| lyric.clone());
                    return Ok(PhonemizerResult { phonemes: vec![Phoneme::new(base, 0), ending(end)] });
                }
            }
        }

        if oto_at(&vc_phoneme, tone, &a0).is_some() {
            return Ok(PhonemizerResult { phonemes: vec![Phoneme::new(vc_phoneme, -vc_len), Phoneme::new(cv_alias, 0)] });
        }
        Ok(PhonemizerResult::simple(cv_oto_simple.unwrap_or(lyric)))
    }
}
