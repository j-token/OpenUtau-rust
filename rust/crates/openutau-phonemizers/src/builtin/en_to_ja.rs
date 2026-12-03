//! `ENtoJAPhonemizer` (TUBS, Cadlaxa): English lyrics on Japanese banks, spelled in kana through the
//! YAML `wanakana` table; and `FILtoJAPhonemizer`, which C# derives from it for Filipino lyrics.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use indexmap::IndexMap;
use openutau_core::api::{Note, PhonemeAttributes};
use serde_yaml::Value;

use super::syllable_helpers::{merge_special_clusters, split_list, validate_alias_then};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Replacement, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::data;
use crate::g2p::{arpabet_plus_g2p, G2pFallbacks, G2pRef};
use crate::util::{last_char_string, to_lower_invariant, to_upper_invariant};
use crate::wanakana;
use crate::yaml_util;

const ENGLISH_VOWELS: &str = "aa,ax,ae,ah,ao,aw,ay,eh,er,ey,ih,iy,ow,oy,uh,uw,a,e,i,o,u";
const FILIPINO_VOWELS: &str = "a,e,i,o,u";
const CONSONANTS: &str = "b,ch,d,dh,dr,dx,f,g,hh,jh,k,l,m,n,ng,p,q,r,s,sh,t,th,tr,v,w,y,z";

const SPECIAL_CLUSTERS: &[&str] = &["ky", "gy", "ts", "ny", "hy", "by", "py", "my", "ry", "ly"];

const ALT_CV: &[(&str, &str)] = &[
    ("si", "suli"), ("zi", "zuli"), ("ti", "teli"), ("tu", "tolu"), ("di", "deli"), ("du", "dolu"), ("hu", "holu"),
    ("yi", "i"), ("wu", "u"), ("rra", "wa"), ("rri", "wi"), ("rru", "ru"), ("rre", "we"), ("rro", "ulo"),
];

const EXTRA_CV: &[(&str, &[&str])] = &[
    ("kye", &["ki", "e"]), ("gye", &["gi", "e"]), ("suli", &["se", "i"]), ("she", &["si", "e"]),
    ("zuli", &["ze", "i"]), ("je", &["ji", "e"]), ("teli", &["te", "i"]), ("tolu", &["to", "u"]),
    ("che", &["chi", "e"]), ("tsa", &["tsu", "a"]), ("tsi", &["tsu", "i"]), ("tse", &["tsu", "e"]),
    ("tso", &["tsu", "o"]), ("deli", &["de", "i"]), ("dolu", &["do", "u"]), ("nye", &["ni", "e"]),
    ("hye", &["hi", "e"]), ("holu", &["ho", "u"]), ("fa", &["fu", "a"]), ("fi", &["fu", "i"]),
    ("fe", &["fu", "e"]), ("fo", &["fu", "o"]), ("bye", &["bi", "e"]), ("pye", &["pi", "e"]),
    ("mye", &["mi", "e"]), ("ye", &["i", "e"]), ("rye", &["ri", "e"]), ("wi", &["u", "i"]),
    ("we", &["u", "e"]), ("ulo", &["u", "o"]),
];

fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.iter().find(|(k, _)| *k == key).map(|(_, value)| *value)
}

/// `WanaKana.ToRomaji(alias).Last()`. C# throws when the romaji is empty; that gives `"\0"` here.
fn last_romaji_char(alias: &str) -> String {
    last_char_string(&wanakana::to_romaji(alias))
}

/// The vowel a VCV alias starts with: the last romaji vowel of `safe_vowel`, or `safe_vowel` itself.
fn japanese_vowel(safe_vowel: &str) -> String {
    wanakana::to_romaji(safe_vowel)
        .chars()
        .rev()
        .find(|c| "aeiouAEIOU".contains(*c))
        .map(|c| c.to_ascii_lowercase().to_string())
        .unwrap_or_else(|| safe_vowel.to_string())
}

fn strip_vowel_marks(vowel: &str) -> String {
    vowel.replace(['_', '-'], "").trim().to_string()
}

fn distinct_non_empty(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for item in items {
        if !item.is_empty() && !list.contains(&item) {
            list.push(item);
        }
    }
    list
}

/// `WanaKanaData.FromList` / `ToList`: a scalar, or the non-empty items of a list.
fn yaml_strings(entry: &Value, key: &str) -> Vec<String> {
    match yaml_util::get(entry, key) {
        Some(Value::Sequence(items)) => items.iter().filter_map(yaml_util::scalar).filter(|s| !s.is_empty()).collect(),
        Some(other) => yaml_util::scalar(other).into_iter().collect(),
        None => Vec::new(),
    }
}

pub struct EnToJa {
    state: SyllableBasedState,
    is_filipino: bool,
    transitional_cluster_settings: HashMap<String, bool>,
    /// Romaji keys in YAML order, each with its kana candidates first and the romaji itself last.
    wanakana_dictionary: IndexMap<String, Vec<String>>,
}

impl EnToJa {
    fn new(vowels: &str, is_filipino: bool) -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list(vowels, ',');
        state.consonants = split_list(CONSONANTS, ',');
        EnToJa {
            state,
            is_filipino,
            transitional_cluster_settings: HashMap::new(),
            wanakana_dictionary: IndexMap::new(),
        }
    }

    fn apply_child_yaml(&mut self, text: &str) -> anyhow::Result<()> {
        let doc = yaml_util::parse(text)?;
        for entry in yaml_util::get_seq(&doc, "wanakana").iter().rev() {
            let key = yaml_strings(entry, "roma").concat();
            let value = yaml_strings(entry, "kana").join(" ");
            if key.is_empty() || value.is_empty() {
                continue;
            }
            let candidates = self.wanakana_dictionary.entry(key.clone()).or_default();
            if !candidates.contains(&value) {
                candidates.insert(0, value);
            }
            if !candidates.contains(&key) {
                candidates.push(key);
            }
        }
        self.transitional_cluster_settings.clear();
        for cluster in yaml_util::get_seq(&doc, "transitionalclusters") {
            if let Some(symbol) = yaml_util::get_str(cluster, "symbol").filter(|s| !s.is_empty()) {
                let is_enabled = yaml_util::get_bool(cluster, "value").unwrap_or(true);
                self.transitional_cluster_settings.insert(symbol, is_enabled);
            }
        }
        Ok(())
    }

    fn is_transitional_c_enabled(&self, symbol: &str) -> bool {
        self.transitional_cluster_settings.get(symbol).copied().unwrap_or(true)
    }

    fn single_fallback_rules(&self) -> impl Iterator<Item = &Replacement> {
        self.state.yaml_fallbacks.iter().filter(|r| r.from.len() == 1)
    }

    fn english_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = default_get_symbols(self, note)?;
        let split = original.into_iter().flat_map(|symbol| match symbol.as_str() {
            "dr" => vec!["jh".to_string(), "r".to_string()],
            "tr" => vec!["ch".to_string(), "r".to_string()],
            _ => vec![symbol],
        });
        Some(split.collect())
    }

    /// Greedy split of a lyric missing from the dictionary; apostrophes at either end become `q`.
    fn split_filipino_lyric(&self, lyric: &str) -> Vec<String> {
        let mut lyric = to_lower_invariant(lyric);
        let has_leading_apostrophe = lyric.starts_with('\'');
        let has_trailing_apostrophe = lyric.ends_with('\'');
        if has_leading_apostrophe {
            lyric.remove(0);
        }
        if has_trailing_apostrophe && !lyric.is_empty() {
            lyric.pop();
        }

        let mut consonants = self.get_consonants();
        consonants.sort_by_key(|c| std::cmp::Reverse(c.chars().count()));
        let mut vowels = self.get_vowels();
        vowels.sort_by_key(|v| std::cmp::Reverse(v.chars().count()));

        let mut symbols = Vec::new();
        if has_leading_apostrophe {
            symbols.push("q".to_string());
        }
        let mut rest = lyric.as_str();
        while let Some(first) = rest.chars().next() {
            let known = consonants.iter().chain(&vowels).find(|symbol| rest.starts_with(symbol.as_str()));
            match known {
                Some(symbol) => {
                    symbols.push(symbol.clone());
                    rest = &rest[symbol.len()..];
                }
                None => {
                    symbols.push(first.to_string());
                    rest = &rest[first.len_utf8()..];
                }
            }
        }
        if has_trailing_apostrophe {
            symbols.push("q".to_string());
        }
        symbols
    }

    fn existing(&self, alias: &str, tone: i32, validation_tone: i32) -> Option<String> {
        if self.has_oto(alias, tone) {
            return Some(alias.to_string());
        }
        let validated = self.validate_alias(alias, validation_tone);
        self.has_oto(&validated, tone).then_some(validated)
    }

    /// The first candidate that exists as written or after `ValidateAlias(candidate, validation_tone)`.
    fn first_existing(&self, candidates: &[String], tone: i32, validation_tone: i32) -> Option<String> {
        candidates.iter().find_map(|c| self.existing(c, tone, validation_tone))
    }

    fn has_validated(&self, alias: &str, tone: i32) -> bool {
        self.existing(alias, tone, tone).is_some()
    }

    fn existing_or_validated(&self, alias: &str, tone: i32) -> String {
        if self.has_oto(alias, tone) {
            alias.to_string()
        } else {
            self.validate_alias(alias, tone)
        }
    }

    fn add_if_exists(&self, phonemes: &mut Vec<String>, tone: i32, alias: &str) {
        if self.has_oto(alias, tone) {
            phonemes.push(alias.to_string());
        }
    }

    fn add_first_existing(&self, phonemes: &mut Vec<String>, tone: i32, candidates: &[String]) -> bool {
        match candidates.iter().find(|c| self.has_oto(c, tone)) {
            Some(alias) => {
                phonemes.push(alias.clone());
                true
            }
            None => false,
        }
    }

    fn fallback_vowel(&self, jp_vowel: String, safe_vowel: &str) -> String {
        for rule in self.single_fallback_rules() {
            if let Some(to) = rule.to.first() {
                if rule.from[0] == jp_vowel || rule.from[0] == safe_vowel {
                    return to.clone();
                }
            }
        }
        jp_vowel
    }

    fn mapped_consonant(&self, consonant: &str) -> String {
        self.single_fallback_rules()
            .find(|rule| rule.from[0] == consonant && !rule.to.is_empty())
            .map(|rule| rule.to[0].clone())
            .unwrap_or_else(|| consonant.to_string())
    }

    fn consonant_candidates(&self, consonant: &str) -> Vec<String> {
        let mapped = self.mapped_consonant(consonant);
        let validated_mapped = self.validate_alias(&mapped, 0);
        distinct_non_empty([consonant.to_string(), mapped, self.validate_alias(consonant, 0), validated_mapped])
    }

    /// `HasVc`: a VC, VCC or VC-tail alias after `vowel`. Returns whether one was found, the aliases,
    /// how many consonants they consumed, and whether they include the tail.
    fn has_vc(&self, vowel: &str, cc: &[String], tail: &str, tone: i32) -> (bool, Vec<String>, usize, bool) {
        if vowel.is_empty() || vowel == "-" {
            return (false, Vec::new(), 0, false);
        }
        let safe_vowel = strip_vowel_marks(vowel);
        let jp_vowel = self.fallback_vowel(japanese_vowel(&safe_vowel), &safe_vowel);
        let vowels_to_try = distinct_non_empty([
            vowel.to_string(),
            jp_vowel.clone(),
            self.validate_alias(vowel, 0),
            self.validate_alias(&jp_vowel, 0),
        ]);
        let found = |format: &str| self.has_validated(format, tone).then(|| vec![self.existing_or_validated(format, tone)]);

        let c1 = cc.first().map(String::as_str).unwrap_or("");
        let mut c1_candidates = self.consonant_candidates(c1);

        if let Some(c2) = cc.get(1) {
            let c2_candidates = self.consonant_candidates(c2);
            if !tail.is_empty() {
                for v in &vowels_to_try {
                    for ca in &c1_candidates {
                        for cb in &c2_candidates {
                            let formats = [
                                format!("{v} {ca}{cb} {tail}"),
                                format!("{v} {ca} {cb} {tail}"),
                                format!("{v}{ca} {cb} {tail}"),
                                format!("{v}{ca}{cb} {tail}"),
                                format!("{v} {ca}{cb}{tail}"),
                                format!("{v} {ca} {cb}{tail}"),
                                format!("{v}{ca} {cb}{tail}"),
                                format!("{v}{ca}{cb}{tail}"),
                            ];
                            if let Some(phonemes) = formats.iter().find_map(|f| found(f)) {
                                return (true, phonemes, 2, true);
                            }
                        }
                    }
                }
            }
            for v in &vowels_to_try {
                for ca in &c1_candidates {
                    for cb in &c2_candidates {
                        let formats =
                            [format!("{v} {ca}{cb}"), format!("{v} {ca} {cb}"), format!("{v}{ca} {cb}"), format!("{v}{ca}{cb}")];
                        if let Some(phonemes) = formats.iter().find_map(|f| found(f)) {
                            return (true, phonemes, 1, false);
                        }
                    }
                }
            }
        }

        if cc.is_empty() {
            return (false, Vec::new(), 0, false);
        }
        if c1 == "n" {
            c1_candidates.extend(["ん", "N", "n"].map(String::from));
        }
        for v in &vowels_to_try {
            for ca in &c1_candidates {
                if let Some(phonemes) = [format!("{v} {ca}"), format!("{v}{ca}")].iter().find_map(|f| found(f)) {
                    let consumed_mora = ca == "ん" || ca == "N";
                    return (true, phonemes, usize::from(consumed_mora), false);
                }
            }
        }
        if !tail.is_empty() {
            for v in &vowels_to_try {
                for ca in &c1_candidates {
                    let formats =
                        [format!("{v} {ca} {tail}"), format!("{v}{ca} {tail}"), format!("{v} {ca}{tail}"), format!("{v}{ca}{tail}")];
                    if let Some(phonemes) = formats.iter().find_map(|f| found(f)) {
                        return (true, phonemes, 1, true);
                    }
                }
            }
        }
        (false, Vec::new(), 0, false)
    }

    fn try_vcv(&self, vowel: &str, cv: &str, tone: i32) -> String {
        let safe_vowel = strip_vowel_marks(vowel);
        let mut jp_vowel = if vowel == "-" { "-".to_string() } else { japanese_vowel(&safe_vowel) };
        if let Some(to) = self.single_fallback_rules().find(|r| r.from[0] == jp_vowel && !r.to.is_empty()).map(|r| &r.to[0]) {
            jp_vowel = to.clone();
        }
        if let Some(to) = self.single_fallback_rules().find(|r| r.from[0] == safe_vowel && !r.to.is_empty()).map(|r| &r.to[0]) {
            jp_vowel = to.clone();
        }

        let vcv = format!("{jp_vowel} {cv}");
        if self.has_oto(&vcv, tone) {
            return vcv;
        }
        let vcv_no_space = format!("{jp_vowel}{cv}");
        if self.has_oto(&vcv_no_space, tone) {
            return vcv_no_space;
        }
        let validated = self.validate_alias(&vcv, 0);
        if self.has_oto(&validated, tone) {
            return validated;
        }
        cv.to_string()
    }

    fn fix_cv(&self, cv: &str, tone: i32) -> String {
        let candidates = [cv.to_string(), format!("- {cv}"), format!("-{cv}")];
        self.first_existing(&candidates, tone, 0).unwrap_or_else(|| cv.to_string())
    }

    /// `AliasFormat(alias, "dynMid", tone, "")`, the only format this phonemizer asks for.
    fn mid_cv_alias(&self, consonant: &str, vowel: &str, tone: i32) -> String {
        let spaced = format!("{consonant} {vowel}");
        [format!("{consonant}{vowel}"), spaced.clone(), format!("{consonant}_{vowel}")]
            .into_iter()
            .find(|alias| self.has_oto(alias, tone) || self.has_oto(&self.validate_alias(alias, 0), tone))
            .unwrap_or(spaced)
    }

    fn kana_exists(&self, kana: &str, tone: i32) -> bool {
        if self.has_validated(kana, tone) {
            return true;
        }
        let probes = [
            format!("- {kana}"),
            format!("-{kana}"),
            format!("a {kana}"),
            format!("a{kana}"),
            format!("e {kana}"),
            format!("e{kana}"),
        ];
        probes.iter().any(|probe| self.has_validated(probe, tone))
    }

    /// Romaji keys that spell `rest` from its start, longest first, preferring exact-case matches.
    fn matching_romaji_keys(&self, rest: &[char]) -> Vec<&String> {
        let matching = |ignore_case: bool| {
            let mut keys: Vec<&String> = self
                .wanakana_dictionary
                .keys()
                .filter(|key| {
                    let length = key.chars().count();
                    if length > rest.len() {
                        return false;
                    }
                    let chunk: String = rest[..length].iter().collect();
                    if ignore_case {
                        to_upper_invariant(&chunk) == to_upper_invariant(key)
                    } else {
                        chunk == **key
                    }
                })
                .collect();
            keys.sort_by_key(|key| std::cmp::Reverse(key.chars().count()));
            keys
        };
        let exact = matching(false);
        if exact.is_empty() {
            matching(true)
        } else {
            exact
        }
    }

    /// Spells romaji with the YAML `wanakana` table, preferring kana the bank has.
    fn to_hiragana(&self, alias: &str, tone: i32) -> String {
        let mut fallback_alias = alias.to_string();
        if !self.wanakana_dictionary.contains_key(alias) {
            for rule in self.single_fallback_rules() {
                let from = &rule.from[0];
                let to = rule.to.first().unwrap_or(from);
                if fallback_alias == *from {
                    fallback_alias = to.clone();
                    break;
                }
                if fallback_alias.ends_with(from.as_str()) && from != to && !self.wanakana_dictionary.contains_key(from) {
                    fallback_alias = format!("{}{to}", &fallback_alias[..fallback_alias.len() - from.len()]);
                    break;
                }
            }
        }

        let chars: Vec<char> = fallback_alias.chars().collect();
        let mut converted = String::new();
        let mut i = 0;
        while i < chars.len() {
            let keys = self.matching_romaji_keys(&chars[i..]);
            let available = keys.iter().find_map(|key| {
                self.wanakana_dictionary[*key].iter().find(|kana| self.kana_exists(kana, tone)).map(|kana| (kana, *key))
            });
            if let Some((kana, key)) = available {
                converted.push_str(kana);
                i += key.chars().count();
            } else if let Some(key) = keys.first() {
                match self.wanakana_dictionary[*key].first() {
                    Some(kana) => converted.push_str(kana),
                    None => converted.push(chars[i]),
                }
                i += key.chars().count();
            } else {
                converted.push(chars[i]);
                i += 1;
            }
        }

        for rule in self.single_fallback_rules() {
            let from = &rule.from[0];
            if from.chars().any(|c| c as u32 > 0xFF) {
                converted = converted.replace(from.as_str(), rule.to.first().unwrap_or(from));
            }
        }
        converted
    }

    fn adjust_alias(&self, mut alias: String) -> String {
        if matches!(alias.as_str(), "a dx" | "e dx" | "i dx" | "o dx" | "u dx") {
            return alias.replace("dx", "r");
        }
        let consonants = self.get_consonants();
        let has_any = |alias: &str, firsts: &[&str], c2: &str| firsts.iter().any(|f| alias.contains(&format!("{f} {c2}")));

        for c2 in &consonants {
            alias = alias.replace(&format!("ng {c2}"), &format!("n {c2}"));
        }
        for c2 in &consonants {
            if !has_any(&alias, &["aw", "ew", "ow", "uw"], c2) {
                alias = alias.replace(&format!("r {c2}"), &format!("er {c2}"));
            }
        }
        for c2 in &consonants {
            if !has_any(&alias, &["aw", "ew", "ow", "uw"], c2) {
                alias = alias.replace(&format!("{c2} r"), &format!("{c2} er"));
            }
        }
        for c2 in &consonants {
            if !has_any(&alias, &["aw", "ew", "iw", "ow", "uw"], c2) {
                alias = alias.replace(&format!("w {c2}"), &format!("uw {c2}"));
            }
        }
        for c2 in &consonants {
            if !has_any(&alias, &["aw", "ew", "iw", "ow", "uw"], c2) {
                alias = alias.replace(&format!("{c2} w"), &format!("{c2} uw"));
            }
        }
        if alias == "w -" {
            return "uw -".to_string();
        }
        for c2 in &consonants {
            if !has_any(&alias, &["ay", "ey", "iy", "oy"], c2) {
                alias = alias.replace(&format!("y {c2}"), &format!("i {c2}"));
            }
        }
        if alias == "y -" {
            return "iy -".to_string();
        }
        for c2 in &consonants {
            if !has_any(&alias, &["ay", "ey", "iy", "oy"], c2) {
                alias = alias.replace(&format!("{c2} R"), &format!("{c2} -"));
            }
        }
        for v in self.get_vowels() {
            alias = alias.replace(&format!("{v} -"), &format!("{v} R"));
        }
        alias
    }
}

pub fn en_to_ja_phonemizer() -> SyllableBasedPhonemizer<EnToJa> {
    SyllableBasedPhonemizer(EnToJa::new(ENGLISH_VOWELS, false))
}

pub fn fil_to_ja_phonemizer() -> SyllableBasedPhonemizer<EnToJa> {
    SyllableBasedPhonemizer(EnToJa::new(FILIPINO_VOWELS, true))
}

impl SyllableBased for EnToJa {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some(String::new())
    }

    fn enable_phoneme_tokenization(&self) -> bool {
        true
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some(if self.is_filipino { "fil2ja.yaml" } else { "en2ja.yaml" })
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(if self.is_filipino { data::FIL2JA_TEMPLATE } else { data::EN2JA_TEMPLATE })
    }

    fn yaml_version(&self) -> Option<&'static str> {
        Some(if self.is_filipino { "1.0" } else { "1.2.1" })
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        vec![arpabet_plus_g2p()]
    }

    fn load_base_dictionary(&self) -> G2pRef {
        if self.is_filipino {
            return Arc::new(G2pFallbacks::new(Vec::new()));
        }
        crate::base::syllable_based::default_load_base_dictionary(self)
    }

    /// C# `SetSinger` reads the `wanakana` and `transitionalclusters` sections after the base class
    /// has loaded the singer; here that happens once the YAML files are applied.
    fn init(&mut self) {
        let Some(file_name) = self.yaml_file_name() else {
            return;
        };
        let global_file = self.state.ctx.plugin_dir.join(file_name);
        let singer_file = self.state.singer.as_ref().map(|s| Path::new(&s.location()).join(file_name));
        let mut files = Vec::new();
        if global_file.exists() {
            files.push(global_file.clone());
        }
        if let Some(singer_file) = singer_file.filter(|f| f.exists() && *f != global_file) {
            files.push(singer_file);
        }

        self.wanakana_dictionary.clear();
        for file in files {
            let loaded = std::fs::read(&file)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| self.apply_child_yaml(&String::from_utf8_lossy(&bytes)));
            if let Err(e) = loaded {
                log::error!("Failed to parse yaml data from {}: {e:#}", file.display());
            }
        }
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = self.english_symbols(note);
        if !self.is_filipino {
            return original;
        }
        match note.lyric.as_str() {
            "ng" => return Some(["n", "a", "ng"].map(String::from).to_vec()),
            "mga" => return Some(["m", "a", "ng", "a"].map(String::from).to_vec()),
            _ => {}
        }
        Some(original.unwrap_or_else(|| self.split_filipino_lyric(&note.lyric)))
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        validate_alias_then(self, alias, tone, |alias| self.adjust_alias(alias))
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        let parts: Vec<&str> = alias.split(' ').filter(|p| !p.is_empty()).collect();
        if let [first, cv] = parts[..] {
            let vowels = self.get_vowels();
            let starts_with_vowel = vowels.iter().any(|v| v == first) || first == "n" || first == "N";
            if starts_with_vowel {
                let is_japanese_vcv = cv.chars().any(|c| c as u32 > 0xFF);
                let clean_cv: String = cv.chars().take_while(|c| !c.is_numeric() && *c != '_' && *c != '#').collect();
                let is_romaji_vcv = vowels.iter().any(|v| clean_cv.ends_with(v.as_str()));
                if is_romaji_vcv || is_japanese_vcv {
                    return self.get_transition_basic_length_ms_by_constant() * 1.3;
                }
            }
        }
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let mut prev_v = self.replace_phoneme(&syllable.prev_v, tone);
        let v = self.replace_phoneme(&syllable.v, vowel_tone);
        let replaced_cc: Vec<String> = syllable.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();

        if self.can_make_alias_extension(&syllable) {
            return vec![None];
        }
        if prev_v.is_empty() {
            prev_v = "-".to_string();
        }
        let cc = merge_special_clusters(&replaced_cc, SPECIAL_CLUSTERS);
        let mut phonemes: Vec<String> = Vec::new();

        let final_cons = cc.last().cloned().unwrap_or_default();
        if !cc.is_empty() {
            let (has_vc, vc_phonemes, vc_consumed, _) = self.has_vc(&prev_v, &cc, "", tone);
            let mut using_vc = has_vc;

            let mut start_alias_consumed = None;
            if prev_v == "-" {
                for count in (2..=cc.len()).rev() {
                    let spaced = cc[..count].join(" ");
                    let merged = cc[..count].concat();
                    let candidates = [format!("- {spaced}"), format!("-{spaced}"), format!("- {merged}"), format!("-{merged}")];
                    if let Some(alias) = self.first_existing(&candidates, tone, tone) {
                        phonemes.push(alias);
                        start_alias_consumed = Some(count);
                        break;
                    }
                }
                if start_alias_consumed.is_none() {
                    let first = &cc[0];
                    let single_start = self
                        .first_existing(&[format!("- {first}"), format!("-{first}")], tone, tone)
                        .or_else(|| if cc.len() > 1 { self.existing(first, tone, tone) } else { None });
                    if let Some(alias) = single_start {
                        phonemes.push(alias);
                        start_alias_consumed = Some(1);
                    }
                }
            }

            let start = match start_alias_consumed {
                Some(count) => {
                    using_vc = true;
                    count
                }
                None => {
                    phonemes.extend(vc_phonemes);
                    vc_consumed
                }
            };
            if let Some(last) = phonemes.last() {
                prev_v = last_romaji_char(last);
            }

            let mut next_i = start;
            while next_i + 1 < cc.len() {
                let i = next_i;
                next_i += 1;

                let rest = &cc[i + 1..];
                let whole_cluster_step = cc.len() - 2 - i;
                let pair_spaced = format!("{} {}", cc[i], cc[i + 1]);
                let pair = format!("{}{}", cc[i], cc[i + 1]);
                let cluster = [
                    format!("{} {}", cc[i], rest.concat()),
                    format!("{} {}", cc[i], rest.join(" ")),
                    format!("{}{}", cc[i], rest.concat()),
                ]
                .into_iter()
                .find(|alias| self.has_oto(alias, tone))
                .map(|alias| (alias, whole_cluster_step))
                .or_else(|| self.first_existing(&[pair_spaced, pair], tone, tone).map(|alias| (alias, 0)));
                if let Some((alias, step)) = cluster {
                    self.add_if_exists(&mut phonemes, tone, &alias);
                    prev_v = last_romaji_char(&alias);
                    next_i += step;
                    continue;
                }

                let consonant = &cc[i];
                let is_stop = self.state.stop.contains(consonant);
                let roman_c = self.existing(consonant, tone, tone);
                let is_transition_enabled = cc.len() != 2 || self.is_transitional_c_enabled(consonant);
                if is_stop && using_vc && i == start && cc.len() <= 2 && roman_c.is_none() {
                    continue;
                }

                if is_stop {
                    let selected = roman_c.or_else(|| {
                        let hiragana_stop = self.to_hiragana(consonant, tone);
                        let hiragana_stop_vcv = self.try_vcv(&prev_v, &hiragana_stop, tone);
                        if self.has_oto(&hiragana_stop_vcv, tone) {
                            using_vc = true;
                            return Some(hiragana_stop_vcv);
                        }
                        self.existing(&hiragana_stop, tone, tone)
                    });
                    if let Some(alias) = selected.filter(|_| is_transition_enabled) {
                        self.add_if_exists(&mut phonemes, tone, &alias);
                        prev_v = last_romaji_char(&alias);
                    }
                    continue;
                }

                if using_vc && i == start {
                    let is_affricate = self.state.affricate.contains(consonant);
                    let selected = roman_c.or_else(|| {
                        if !is_affricate {
                            return None;
                        }
                        let hiragana_affricate = self.to_hiragana(consonant, tone);
                        let hiragana_vcv = self.try_vcv(&prev_v, &hiragana_affricate, tone);
                        if self.has_oto(&hiragana_vcv, tone) {
                            return Some(hiragana_vcv);
                        }
                        self.existing(&hiragana_affricate, tone, tone)
                    });
                    if let Some(alias) = selected.filter(|_| is_transition_enabled) {
                        self.add_if_exists(&mut phonemes, tone, &alias);
                        prev_v = last_romaji_char(&alias);
                    }
                    continue;
                }

                if is_transition_enabled {
                    let hiragana_cc = self.to_hiragana(consonant, tone);
                    let hiragana_vcv = self.try_vcv(&prev_v, &hiragana_cc, tone);
                    if self.has_oto(&hiragana_vcv, tone) {
                        self.add_if_exists(&mut phonemes, tone, &hiragana_vcv);
                        prev_v = last_romaji_char(&hiragana_vcv);
                        using_vc = true;
                    } else if self.has_oto(&hiragana_cc, tone) {
                        self.add_if_exists(&mut phonemes, tone, &hiragana_cc);
                        prev_v = last_romaji_char(&hiragana_cc);
                    }
                }
            }
        }

        let cv = format!("{final_cons}{v}");
        let crv = format!("{final_cons} {v}");
        let kana_cv = self.to_hiragana(&cv, vowel_tone);
        let kana_vcv = self.try_vcv(&prev_v, &kana_cv, vowel_tone);
        let fixed_kana_cv = self.fix_cv(&kana_cv, vowel_tone);
        let hiragana_cv = if self.has_validated(&kana_vcv, vowel_tone) {
            kana_vcv
        } else if self.has_validated(&fixed_kana_cv, vowel_tone) {
            fixed_kana_cv
        } else if self.has_validated(&crv, vowel_tone) || self.has_validated(&cv, vowel_tone) {
            self.fix_cv(&self.mid_cv_alias(&final_cons, &v, vowel_tone), vowel_tone)
        } else {
            fixed_kana_cv
        };

        let is_start = syllable.prev_v.is_empty() || prev_v == "-";
        let dash_cv = format!("- {hiragana_cv}");
        let dash_cv_no_space = format!("-{hiragana_cv}");
        let final_candidates = if is_start && cc.len() <= 1 {
            vec![dash_cv, dash_cv_no_space, hiragana_cv.clone(), format!("- {cv}"), format!("-{cv}"), cv.clone(), crv]
        } else {
            vec![hiragana_cv.clone(), dash_cv, dash_cv_no_space, cv.clone()]
        };

        if let Some(final_alias) = self.first_existing(&final_candidates, vowel_tone, vowel_tone) {
            if is_start && cc.len() == 1 && final_alias.starts_with('-') {
                let c = &cc[0];
                let kana_c = self.to_hiragana(c, tone);
                let onsets = [format!("- {c}"), format!("-{c}"), format!("- {kana_c}"), format!("-{kana_c}")];
                let validated_onsets: Vec<String> = onsets.iter().map(|o| self.validate_alias(o, tone)).collect();
                phonemes.retain(|p| !onsets.contains(p) && !validated_onsets.contains(p));
            }
            phonemes.push(final_alias);
            return phonemes.into_iter().map(Some).collect();
        }

        let substitute_cv = lookup(ALT_CV, &cv);
        if let Some(substitute) = substitute_cv {
            let alt_kana = self.to_hiragana(substitute, vowel_tone);
            let alt_vcv = self.try_vcv(&prev_v, &alt_kana, vowel_tone);
            let alt_alias = if self.has_validated(&alt_vcv, vowel_tone) {
                Some(self.existing_or_validated(&alt_vcv, vowel_tone))
            } else if self.has_validated(&alt_kana, vowel_tone) {
                Some(self.fix_cv(&alt_kana, vowel_tone))
            } else if self.has_validated(substitute, vowel_tone) {
                Some(self.fix_cv(substitute, vowel_tone))
            } else {
                None
            };
            if let Some(alias) = alt_alias {
                phonemes.push(alias);
                return phonemes.into_iter().map(Some).collect();
            }
        }

        let split_cv = lookup(EXTRA_CV, &cv).or_else(|| substitute_cv.and_then(|s| lookup(EXTRA_CV, s)));
        for part in split_cv.unwrap_or_default() {
            if *part == prev_v {
                continue;
            }
            let converted = self.to_hiragana(part, vowel_tone);
            let candidate = if prev_v == "-" || prev_v.is_empty() {
                self.fix_cv(&converted, vowel_tone)
            } else {
                self.try_vcv(&prev_v, &converted, vowel_tone)
            };
            if self.has_validated(&candidate, vowel_tone) {
                phonemes.push(self.existing_or_validated(&candidate, vowel_tone));
            } else {
                phonemes.push(converted);
            }
            prev_v = last_char_string(part);
        }
        phonemes.into_iter().map(Some).collect()
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let tone = ending.tone;
        let mut prev_v = self.replace_phoneme(&ending.prev_v, tone);
        let replaced_cc: Vec<String> = ending.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let tail = if ending.has_tail() { self.replace_phoneme(&ending.tail, tone) } else { "-".to_string() };
        let cc = merge_special_clusters(&replaced_cc, SPECIAL_CLUSTERS);
        let is_ending_vc = ending.is_ending_vc_with_one_consonant() || ending.is_ending_vc_with_more_than_one_consonant();
        let mut phonemes: Vec<String> = Vec::new();
        let mut added_ending = false;

        if !cc.is_empty() {
            let (has_vc, vc_phonemes, start, is_tail) = self.has_vc(&prev_v, &cc, &tail, tone);
            let mut using_vc = has_vc;
            phonemes.extend(vc_phonemes);
            added_ending |= is_tail;
            if let Some(last) = phonemes.last() {
                prev_v = last_romaji_char(last);
            }

            let mut next_i = start;
            while next_i < cc.len() {
                let i = next_i;
                next_i += 1;
                let is_last = i + 1 == cc.len();
                let mut selected: Option<String> = None;
                let mut step = 0;

                let is_cc_ending_index = i + 2 == cc.len();
                let is_cc_ending_skipped = is_last && start + 2 > cc.len() && cc.len() > 1;
                if (is_cc_ending_index || is_cc_ending_skipped) && ending.is_ending_vc_with_more_than_one_consonant() {
                    let (c1, c2) = (&cc[cc.len() - 2], &cc[cc.len() - 1]);
                    let cluster_ends = [
                        format!("{c1} {c2} {tail}"),
                        format!("{c1}{c2} {tail}"),
                        format!("{c1} {c2}{tail}"),
                        format!("{c1}{c2}{tail}"),
                    ];
                    if let Some(alias) = self.first_existing(&cluster_ends, tone, 0) {
                        selected = Some(alias);
                        step = usize::from(is_cc_ending_index);
                        added_ending = true;
                    }
                }

                if selected.is_none() && matches!(cc[i].as_str(), "n" | "w" | "y") {
                    let hiragana_n = self.to_hiragana(&cc[i], tone);
                    let hiragana_n_vcv = self.try_vcv(&prev_v, &hiragana_n, tone);
                    let has_vcv = hiragana_n_vcv != hiragana_n && self.has_validated(&hiragana_n_vcv, tone);
                    let has_kana = self.has_validated(&hiragana_n, tone);
                    if (is_last || has_vcv) && (has_vcv || has_kana) {
                        let mora = if has_vcv { &hiragana_n_vcv } else { &hiragana_n };
                        let mora = self.existing_or_validated(mora, tone);
                        using_vc = true;
                        if is_last {
                            self.add_if_exists(&mut phonemes, tone, &mora);
                            prev_v = last_romaji_char(&mora);
                            let c = &cc[i];
                            let n_tails =
                                [format!("{c} {tail}"), format!("{c} R"), format!("{c}{tail}"), format!("{c} -"), format!("{c}-")];
                            added_ending |= self.add_first_existing(&mut phonemes, tone, &n_tails);
                            continue;
                        }
                        selected = Some(mora);
                    }
                }

                if selected.is_none() && is_last && is_ending_vc {
                    let c = &cc[i];
                    let validated = self.validate_alias(c, 0);
                    let ends = [
                        format!("{c} {tail}"),
                        format!("{c} R"),
                        format!("{c}{tail}"),
                        format!("{c} -"),
                        format!("{c}-"),
                        c.clone(),
                        format!("{validated} {tail}"),
                        format!("{validated} R"),
                        format!("{validated}{tail}"),
                        format!("{validated} -"),
                        format!("{validated}-"),
                        validated.clone(),
                    ];
                    if let Some(alias) = ends.into_iter().find(|a| self.has_oto(a, tone)) {
                        selected = Some(alias);
                        added_ending = true;
                    }
                }

                if selected.is_none() && !is_last {
                    let rest = &cc[i + 1..];
                    let pair_spaced = format!("{} {}", cc[i], cc[i + 1]);
                    let pair = format!("{}{}", cc[i], cc[i + 1]);
                    let cluster = [
                        format!("{} {}", cc[i], rest.concat()),
                        format!("{} {}", cc[i], rest.join(" ")),
                        format!("{}{}", cc[i], rest.concat()),
                    ]
                    .into_iter()
                    .find(|alias| self.has_oto(alias, tone))
                    .map(|alias| (alias, cc.len() - 1 - i))
                    .or_else(|| self.first_existing(&[pair_spaced, pair], tone, 0).map(|alias| (alias, 0)));
                    if let Some((alias, cluster_step)) = cluster {
                        selected = Some(alias);
                        step = cluster_step;
                    }
                }

                let skip_singular = using_vc && i == start;
                if selected.is_none() && !skip_singular {
                    selected = self.existing(&cc[i], tone, 0);
                }

                if let Some(alias) = selected {
                    self.add_if_exists(&mut phonemes, tone, &alias);
                    prev_v = last_romaji_char(&alias);
                    next_i += step;
                    continue;
                }
                if skip_singular {
                    continue;
                }
                let hiragana = self.to_hiragana(&cc[i], tone);
                let hiragana_vcv = self.try_vcv(&prev_v, &hiragana, tone);
                if self.has_oto(&hiragana_vcv, tone) {
                    self.add_if_exists(&mut phonemes, tone, &hiragana_vcv);
                    prev_v = last_romaji_char(&hiragana_vcv);
                    using_vc = true;
                } else if self.has_oto(&hiragana, tone) {
                    self.add_if_exists(&mut phonemes, tone, &hiragana);
                    prev_v = last_romaji_char(&hiragana);
                } else {
                    let fallbacks = [self.validate_alias(&hiragana, 0), cc[i].clone(), self.validate_alias(&cc[i], 0)];
                    self.add_first_existing(&mut phonemes, tone, &fallbacks);
                    prev_v = last_romaji_char(&hiragana);
                }
            }
        }

        if ending.is_ending_v() {
            if !prev_v.is_empty() && prev_v != "-" {
                let validated = self.validate_alias(&prev_v, 0);
                let tails = [
                    format!("{prev_v} {tail}"),
                    format!("{prev_v} R"),
                    format!("{prev_v}{tail}"),
                    format!("{validated} {tail}"),
                    format!("{validated} R"),
                    format!("{validated}{tail}"),
                ];
                self.add_first_existing(&mut phonemes, tone, &tails);
            }
        } else if !added_ending && is_ending_vc {
            if let Some(last) = cc.last() {
                let validated = self.validate_alias(last, 0);
                let tails = [
                    format!("{last} {tail}"),
                    format!("{last} R"),
                    format!("{last}{tail}"),
                    format!("{validated} {tail}"),
                    format!("{validated} R"),
                    format!("{validated}{tail}"),
                ];
                self.add_first_existing(&mut phonemes, tone, &tails);
            }
        }
        phonemes.into_iter().map(Some).collect()
    }
}
