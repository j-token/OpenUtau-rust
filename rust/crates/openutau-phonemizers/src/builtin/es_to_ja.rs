//! `EStoJAPhonemizer` (Lotte V): Spanish lyrics on Japanese banks, after TUBS' English to Japanese
//! phonemizer. It always uses seseo, because the Japanese "z" is far from the Spanish one.

use std::collections::HashMap;

use openutau_core::api::PhonemeAttributes;

use super::syllable_helpers::{merge_special_clusters, split_list};
use crate::base::syllable_based::{Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState};
use crate::g2p::{spanish_g2p, G2pRef};
use crate::util::last_char_string;
use crate::wanakana;

const VOWELS: &[&str] = &["a", "i", "u", "e", "o"];
const CONSONANTS: &str = "b by B By ch d dy D Dy f g gy G Gy h hh hy I j k ky l ly m my n ny p py r ry rr rry s sh t ty ts U w x y Y z";

const DICTIONARY_PHONEMES_REPLACEMENT: &[(&str, &str)] = &[
    ("a", "a"), ("b", "b"), ("B", "b"), ("ch", "ch"), ("d", "d"), ("D", "d"), ("e", "e"), ("f", "f"), ("g", "g"),
    ("G", "g"), ("hh", "hh"), ("i", "i"), ("I", "y"), ("ll", "j"), ("k", "k"), ("l", "l"), ("m", "m"), ("n", "n"),
    ("gn", "ny"), ("o", "o"), ("p", "p"), ("r", "r"), ("rr", "rr"), ("s", "s"), ("t", "t"), ("u", "u"), ("U", "w"),
    ("w", "w"), ("x", "h"), ("y", "y"), ("Y", "y"), ("z", "z"),
];

const STARTING_CONSONANT: &[(&str, &str)] = &[
    ("", ""), ("b", "b"), ("by", "by"), ("bw", "bw"), ("B", "b"), ("By", "by"), ("Bw", "bw"), ("ch", "ch"),
    ("chy", "chy"), ("chw", "chw"), ("d", "d"), ("dy", "dy"), ("dw", "dw"), ("D", "d"), ("Dy", "dy"), ("Dw", "dw"),
    ("f", "f"), ("fy", "fy"), ("fw", "fw"), ("g", "g"), ("gy", "gy"), ("gw", "gw"), ("G", "g"), ("Gy", "gy"),
    ("Gw", "gw"), ("h", "h"), ("hy", "hy"), ("hw", "hw"), ("j", "j"), ("jy", "j"), ("jw", "jw"), ("k", "k"),
    ("ky", "ky"), ("kw", "kw"), ("l", "r"), ("ly", "ry"), ("lw", "rw"), ("m", "m"), ("my", "my"), ("mw", "mw"),
    ("n", "n"), ("ny", "ny"), ("nw", "nw"), ("p", "p"), ("py", "py"), ("pw", "pw"), ("r", "r"), ("ry", "ry"),
    ("rw", "rw"), ("rr", "rr"), ("rry", "rry"), ("rrw", "rrw"), ("s", "s"), ("sy", "sy"), ("sw", "sw"), ("t", "t"),
    ("ty", "ty"), ("tw", "tw"), ("w", "w"), ("y", "y"), ("z", "s"), ("zy", "sy"), ("zw", "sw"),
];

const SOLO_CONSONANT: &[(&str, &str)] = &[
    ("b", "ぶ"), ("by", "び"), ("bw", "ぶ"), ("B", "ぶ"), ("By", "ヴぃ"), ("Bw", "ぶ"), ("ch", "ちゅ"), ("chy", "ち"),
    ("chw", "ちゅ"), ("d", "ど"), ("dy", "でぃ"), ("dw", "どぅ"), ("D", "ど"), ("Dy", "でぃ"), ("Dw", "どぅ"),
    ("f", "ふ"), ("fy", "ふぃ"), ("fw", "ふ"), ("g", "ぐ"), ("gy", "ぎ"), ("gw", "ぐ"), ("G", "ぐ"), ("Gy", "ぎ"),
    ("Gw", "ぐ"), ("h", "ほ"), ("hy", "ひ"), ("hw", "ほ"), ("hh", "息"), ("I", "い"), ("j", "じゅ"), ("jy", "じ"),
    ("jw", "じゅ"), ("k", "く"), ("ky", "き"), ("kw", "く"), ("l", "る"), ("ly", "り"), ("lw", "る"), ("m", "ん"),
    ("my", "み"), ("mw", "む"), ("n", "ん"), ("ny", "に"), ("nw", "ぬ"), ("p", "ぷ"), ("py", "ぴ"), ("pw", "ぷ"),
    ("r", "る"), ("ry", "り"), ("rw", "る"), ("rr", "る"), ("rry", "り"), ("rrw", "る"), ("s", "す"), ("sy", "すぃ"),
    ("sw", "す"), ("t", "と"), ("ty", "てぃ"), ("tw", "とぅ"), ("U", "う"), ("w", "う"), ("y", "い"), ("z", "す"),
    ("zy", "すぃ"), ("zw", "す"),
];

const SPECIAL_CLUSTERS: &[&str] = &[
    "ky", "kw", "gy", "gw", "Gy", "Gw", "sy", "sw", "zy", "zw", "jy", "jw", "ty", "tw", "chy", "chw", "dy", "dw", "Dy",
    "Dw", "ny", "nw", "nyw", "hy", "hw", "by", "bw", "By", "Bw", "py", "pw", "my", "mw", "ry", "rw", "rry", "rrw", "ly",
    "lw",
];

const ALT_CV: &[(&str, &str)] = &[
    ("kwa", "kula"), ("kwi", "kuli"), ("kwe", "kule"), ("kwo", "kulo"), ("gwa", "gula"), ("gwi", "guli"),
    ("gwe", "gule"), ("gwo", "gulo"), ("Gwa", "gula"), ("Gwi", "guli"), ("Gwe", "gule"), ("Gwo", "gulo"),
    ("si", "suli"), ("sya", "sulya"), ("syu", "sulyu"), ("sye", "sulile"), ("syo", "sulyo"), ("swa", "sula"),
    ("swi", "sui"), ("swe", "sule"), ("swo", "sulo"), ("zi", "suli"), ("zya", "sulya"), ("zyu", "sulyu"),
    ("zye", "sulile"), ("zyo", "sulyo"), ("zwa", "sula"), ("zwi", "sui"), ("zwe", "sule"), ("zwo", "sulo"),
    ("ti", "teli"), ("tya", "telya"), ("tyu", "telyu"), ("tye", "tele"), ("tyo", "telyo"), ("tu", "tolu"),
    ("twa", "tola"), ("twi", "toli"), ("twe", "tole"), ("two", "tolo"), ("di", "deli"), ("dya", "delya"),
    ("dyu", "delyu"), ("dye", "dele"), ("dyo", "delyo"), ("du", "dolu"), ("dwa", "dola"), ("dwi", "doli"),
    ("dwe", "dole"), ("dwo", "dolo"), ("Di", "deli"), ("Dya", "delya"), ("Dyu", "delyu"), ("Dye", "dele"),
    ("Dyo", "delyo"), ("Du", "dolu"), ("Dwa", "dola"), ("Dwi", "doli"), ("Dwe", "dole"), ("Dwo", "dolo"),
    ("nwa", "nula"), ("nwi", "nuli"), ("nwe", "nule"), ("nwo", "nulo"), ("hwa", "hola"), ("hwi", "holi"),
    ("hwe", "hole"), ("hwo", "holo"), ("fwa", "fua"), ("fwi", "fui"), ("fwe", "fue"), ("fwo", "fuo"),
    ("bwa", "bula"), ("bwi", "buli"), ("bwe", "bule"), ("bwo", "bulo"), ("Bwa", "bula"), ("Bwi", "buli"),
    ("Bwe", "bule"), ("Bwo", "bulo"), ("pwa", "pula"), ("pwi", "puli"), ("pwe", "pule"), ("pwo", "pulo"),
    ("hu", "holu"), ("mwa", "mula"), ("mwi", "muli"), ("mwe", "mule"), ("mwo", "mulo"), ("yi", "i"),
    ("rwa", "rula"), ("rwi", "ruli"), ("rwe", "rule"), ("rwo", "rulo"), ("wu", "u"), ("wi", "uli"), ("we", "ule"),
    ("wo", "ulo"),
];

const CONDITIONAL_ALT: &[(&str, &str)] = &[("uli", "wi"), ("ule", "we"), ("ulo", "wo")];

const EXTRA_CV: &[(&str, &[&str])] = &[
    ("rr", &["ru", "ru", "ru"]), ("rra", &["ra", "ra", "ra"]), ("rri", &["ri", "ri", "ri"]),
    ("rru", &["ru", "ru", "ru"]), ("rre", &["re", "re", "re"]), ("rro", &["ro", "ro", "ro"]),
    ("rrya", &["ri", "ri", "rya"]), ("rryu", &["ri", "ri", "ryu"]), ("rrye", &["ri", "ri", "rye"]),
    ("rryo", &["ri", "ri", "ryo"]), ("rrwa", &["ru", "ru", "wa"]), ("rrwi", &["ru", "ru", "uli"]),
    ("rrwe", &["ru", "ru", "ule"]), ("rrwo", &["ru", "ru", "ulo"]), ("kye", &["ki", "e"]), ("kula", &["ku", "wa"]),
    ("kuli", &["ku", "uli"]), ("kule", &["ku", "ule"]), ("kulo", &["ku", "ulo"]), ("gye", &["gi", "e"]),
    ("gula", &["gu", "wa"]), ("guli", &["gu", "uli"]), ("gule", &["gu", "ule"]), ("gulo", &["gu", "ulo"]),
    ("suli", &["se", "i"]), ("sulya", &["suli", "ya"]), ("sulyu", &["suli", "yu"]), ("sulile", &["suli", "ye"]),
    ("sulyo", &["suli", "yo"]), ("sula", &["su", "wa"]), ("sui", &["su", "uli"]), ("sule", &["su", "ule"]),
    ("sulo", &["su", "ulo"]), ("je", &["ji", "e"]), ("jya", &["ji", "ya"]), ("jye", &["ji", "e"]),
    ("jyo", &["ji", "yo"]), ("jyu", &["ji", "yu"]), ("jwa", &["ju", "wa"]), ("jwi", &["ju", "uli"]),
    ("jwe", &["ju", "ule"]), ("jwo", &["ju", "ulo"]), ("teli", &["te", "i"]), ("telya", &["teli", "ya"]),
    ("telyu", &["teli", "yu"]), ("tele", &["teli", "ye"]), ("telyo", &["teli", "yo"]), ("tolu", &["to", "u"]),
    ("tola", &["tolu", "wa"]), ("toli", &["tolu", "uli"]), ("tole", &["tolu", "ule"]), ("tolo", &["tolu", "ulo"]),
    ("che", &["chi", "e"]), ("chya", &["chi", "ya"]), ("chye", &["chi", "e"]), ("chyo", &["chi", "yo"]),
    ("chyu", &["chi", "yu"]), ("chwa", &["chu", "wa"]), ("chwi", &["chu", "uli"]), ("chwe", &["chu", "ule"]),
    ("chwo", &["chu", "ulo"]), ("deli", &["de", "i"]), ("delya", &["deli", "ya"]), ("delyu", &["deli", "yu"]),
    ("dele", &["deli", "ye"]), ("delyo", &["deli", "yo"]), ("dolu", &["do", "u"]), ("dola", &["dolu", "wa"]),
    ("doli", &["dolu", "uli"]), ("dole", &["dolu", "ule"]), ("dolo", &["dolu", "ulo"]), ("nye", &["ni", "e"]),
    ("nula", &["nu", "wa"]), ("nuli", &["nu", "uli"]), ("nule", &["nu", "ule"]), ("nulo", &["nu", "ulo"]),
    ("hye", &["hi", "e"]), ("holu", &["ho", "u"]), ("hola", &["ho", "wa"]), ("holi", &["ho", "uli"]),
    ("hole", &["ho", "ule"]), ("holo", &["ho", "ulo"]), ("fa", &["fu", "a"]), ("fi", &["fu", "i"]),
    ("fe", &["fu", "e"]), ("fo", &["fu", "o"]), ("fua", &["fu", "wa"]), ("fui", &["fu", "uli"]),
    ("fue", &["fu", "ule"]), ("fuo", &["fu", "ulo"]), ("fya", &["fi", "ya"]), ("fyu", &["fi", "yu"]),
    ("fye", &["fi", "ye"]), ("fyo", &["fi", "yo"]), ("bye", &["bi", "e"]), ("bula", &["bu", "wa"]),
    ("buli", &["bu", "uli"]), ("bule", &["bu", "ule"]), ("bulo", &["bu", "ulo"]), ("pye", &["pi", "e"]),
    ("pula", &["pu", "wa"]), ("puli", &["pu", "uli"]), ("pule", &["pu", "ule"]), ("pulo", &["pu", "ulo"]),
    ("mye", &["mi", "e"]), ("mula", &["mu", "wa"]), ("muli", &["mu", "uli"]), ("mule", &["mu", "ule"]),
    ("mulo", &["mu", "ulo"]), ("ye", &["i", "e"]), ("rye", &["ri", "e"]), ("rula", &["ru", "wa"]),
    ("ruli", &["ru", "uli"]), ("rule", &["ru", "ule"]), ("rulo", &["ru", "ulo"]), ("uli", &["u", "i"]),
    ("ule", &["u", "e"]), ("ulo", &["u", "o"]),
];

const AFFRICATES: &[&str] = &["ch", "j"];

fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.iter().find(|(k, _)| *k == key).map(|(_, value)| *value)
}

/// `StartingConsonant[c]`; C# throws `KeyNotFoundException` for symbols missing from the table.
fn starting_consonant(consonant: &str) -> &'static str {
    lookup(STARTING_CONSONANT, consonant).unwrap_or("")
}

/// `SoloConsonant[c]`; C# throws `KeyNotFoundException` for symbols missing from the table.
fn solo_consonant(consonant: &str) -> &'static str {
    lookup(SOLO_CONSONANT, consonant).unwrap_or("")
}

fn to_hiragana(romaji: &str) -> String {
    wanakana::to_hiragana(romaji).replace('ゔ', "ヴ")
}

/// `WanaKana.ToRomaji(kana).Last()`. C# throws when the romaji is empty; that gives `"\0"` here.
fn last_romaji_char(kana: &str) -> String {
    last_char_string(&wanakana::to_romaji(kana))
}

pub struct EsToJa {
    state: SyllableBasedState,
}

impl Default for EsToJa {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = VOWELS.iter().map(|v| v.to_string()).collect();
        state.consonants = split_list(CONSONANTS, ' ');
        EsToJa { state }
    }
}

pub fn es_to_ja_phonemizer() -> SyllableBasedPhonemizer<EsToJa> {
    SyllableBasedPhonemizer(EsToJa::default())
}

impl EsToJa {
    /// A VC alias after `vowel`, plus the affricate mora when more consonants follow.
    fn has_vc(&self, vowel: &str, consonant: &str, tone: i32, consonant_count: usize) -> Vec<String> {
        if vowel.is_empty() || vowel == "-" {
            return Vec::new();
        }
        let consonant = match consonant {
            "rr" | "l" => "r",
            "rry" | "ly" => "ry",
            other => starting_consonant(other),
        };
        let vc = format!("{vowel} {consonant}");
        let alt_vc = format!("{vowel} {}", consonant.chars().next().map(String::from).unwrap_or_default());
        let mut phonemes = Vec::new();
        if self.has_oto(&vc, tone) {
            phonemes.push(vc);
        } else if self.has_oto(&alt_vc, tone) {
            phonemes.push(alt_vc);
        } else {
            return Vec::new();
        }
        if AFFRICATES.contains(&consonant) && consonant_count > 1 {
            phonemes.push(self.fix_cv(solo_consonant(consonant), tone));
        }
        phonemes
    }

    fn try_vcv(&self, vowel: &str, cv: &str, tone: i32) -> String {
        let vcv = format!("{vowel} {cv}");
        if self.has_oto(&vcv, tone) {
            vcv
        } else {
            self.fix_cv(cv, tone)
        }
    }

    fn fix_cv(&self, cv: &str, tone: i32) -> String {
        let alt = format!("- {cv}");
        if !self.has_oto(cv, tone) && self.has_oto(&alt, tone) {
            alt
        } else {
            cv.to_string()
        }
    }
}

impl SyllableBased for EsToJa {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_es.txt".to_string())
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        DICTIONARY_PHONEMES_REPLACEMENT.iter().map(|(from, to)| (from.to_string(), to.to_string())).collect()
    }

    fn load_base_dictionary(&self) -> G2pRef {
        spanish_g2p()
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        let parts: Vec<&str> = alias.split(' ').filter(|p| !p.is_empty()).collect();
        if let [first, cv] = parts[..] {
            let starts_with_vowel = ["a", "i", "u", "e", "o", "n", "N", "-"].contains(&first);
            let is_romaji_vcv = cv.chars().next_back().is_some_and(|c| VOWELS.contains(&c.to_string().as_str()));
            let is_japanese_vcv = cv.chars().any(|c| c as u32 > 0xFF);
            if starts_with_vowel && (is_romaji_vcv || is_japanese_vcv) {
                return self.get_transition_basic_length_ms_by_constant();
            }
        }
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        if self.can_make_alias_extension(&syllable) {
            return vec![None];
        }
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let v = &syllable.v;
        let mut prev_v = if syllable.prev_v.is_empty() { "-".to_string() } else { syllable.prev_v.clone() };
        let cc = merge_special_clusters(&syllable.cc, SPECIAL_CLUSTERS);
        let mut phonemes: Vec<String> = Vec::new();
        let mut using_vc = false;

        let final_cons = cc.last().map(String::as_str).unwrap_or("");
        if let Some(first) = cc.first() {
            let vc_phonemes = self.has_vc(&prev_v, first, tone, cc.len());
            using_vc = !vc_phonemes.is_empty();
            phonemes.extend(vc_phonemes);
            let start = usize::from(using_vc);
            for consonant in cc.iter().take(cc.len() - 1).skip(start) {
                let mut cons = solo_consonant(consonant).to_string();
                if using_vc {
                    using_vc = false;
                } else {
                    cons = self.try_vcv(&prev_v, &cons, tone);
                }
                if self.has_oto(&cons, tone) {
                    phonemes.push(cons.clone());
                } else if let Some(alt) = lookup(CONDITIONAL_ALT, &cons) {
                    cons = alt.to_string();
                    phonemes.push(self.try_vcv(&prev_v, &cons, tone));
                }
                prev_v = last_romaji_char(&cons);
            }
        }

        let plain_cv = format!("{}{v}", starting_consonant(final_cons));
        let mut cv = lookup(ALT_CV, &plain_cv).map(String::from).unwrap_or(plain_cv);
        let hiragana = to_hiragana(&cv);
        let hiragana =
            if using_vc { self.fix_cv(&hiragana, vowel_tone) } else { self.try_vcv(&prev_v, &hiragana, vowel_tone) };

        let mut split = false;
        if self.has_oto(&hiragana, vowel_tone) {
            phonemes.push(hiragana);
        } else if let Some(alt) = lookup(CONDITIONAL_ALT, &cv) {
            cv = alt.to_string();
            let hiragana = self.try_vcv(&prev_v, &to_hiragana(&cv), vowel_tone);
            if self.has_oto(&hiragana, vowel_tone) {
                phonemes.push(hiragana);
            } else {
                split = true;
            }
        } else {
            split = true;
        }

        if let Some(parts) = lookup(EXTRA_CV, &cv).filter(|_| split) {
            for part in parts {
                if *part != prev_v {
                    phonemes.push(self.try_vcv(&prev_v, &to_hiragana(part), vowel_tone));
                    prev_v = last_char_string(part);
                }
            }
        }
        phonemes.into_iter().map(Some).collect()
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let tone = ending.tone;
        let mut prev_v = ending.prev_v.clone();
        let cc = merge_special_clusters(&ending.cc, SPECIAL_CLUSTERS);
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut using_vc = false;

        for (i, symbol) in cc.iter().enumerate() {
            if i == 0 {
                let vc_phonemes = self.has_vc(&prev_v, symbol, tone, cc.len() + 1);
                using_vc = !vc_phonemes.is_empty();
                phonemes.extend(vc_phonemes.into_iter().map(Some));
                if using_vc {
                    continue;
                }
            }

            let mut solo = if using_vc {
                using_vc = false;
                self.fix_cv(solo_consonant(symbol), tone)
            } else {
                self.try_vcv(&prev_v, solo_consonant(symbol), tone)
            };
            if self.has_oto(&solo, tone) {
                phonemes.push(Some(solo.clone()));
            } else if let Some(alt) = lookup(CONDITIONAL_ALT, &solo) {
                solo = self.try_vcv(&prev_v, alt, tone);
                phonemes.push(Some(solo.clone()));
            }

            if solo.contains('ん') {
                let ends_with_nasal = cc.last().is_some_and(|c| c == "n");
                let ends_with_m = cc.last().is_some_and(|c| c == "m");
                if ending.is_ending_vc_with_one_consonant()
                    || (ending.is_ending_vc_with_more_than_one_consonant() && ends_with_nasal)
                    || ends_with_m
                {
                    self.try_add_phoneme(&mut phonemes, tone, &["n R", "n -", "n-"]);
                }
            }
            prev_v = last_romaji_char(&solo);
        }

        if ending.is_ending_v() {
            self.try_add_phoneme(&mut phonemes, tone, &[format!("{prev_v} R"), format!("{prev_v} -"), format!("{prev_v}-")]);
        }
        phonemes
    }
}
