//! `OpenUtau.Core.Voicevox.SimpleVoicevoxENtoJAPhonemizer` (TUBS & ROKU10SHI): English lyrics as the
//! kana a VOICEVOX singer reads.
//!
//! C# `SetSinger` also calls `VoicevoxUtils.Loaddic` when the singer is a `VoicevoxSinger`. That only
//! fills the global VOICEVOX lyric dictionary, which this phonemizer never reads, and no VOICEVOX singer
//! type exists in Rust yet, so every singer takes the path C# takes when the cast fails.

use std::collections::HashMap;

use openutau_core::api::Note;

use super::syllable_helpers::{merge_special_clusters, split_list};
use super::voicevox_utils::pause_symbol;
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::g2p::{arpabet_g2p, G2pRef};
use crate::wanakana;

const VOWELS: &str = "a i u e o ay ey oy ow aw";
const CONSONANTS: &str = "b by ch d dh f g gy h hy j k ky l ly m my n ny ng p py r ry s sh t ts th v w y z zh";
const DIPHTHONGS: &[&str] = &["ay", "ey", "oy", "ow", "aw"];

const DICTIONARY_PHONEMES_REPLACEMENT: &[(&str, &str)] = &[
    ("aa", "a"), ("ae", "e"), ("ah", "a"), ("ao", "o"), ("aw", "aw"), ("ay", "ay"), ("b", "b"), ("ch", "ch"),
    ("d", "d"), ("dh", "dh"), ("eh", "e"), ("er", "o"), ("ey", "ey"), ("f", "f"), ("g", "g"), ("hh", "h"),
    ("ih", "e"), ("iy", "i"), ("jh", "j"), ("k", "k"), ("l", "l"), ("m", "m"), ("n", "n"), ("ng", "ng"),
    ("ow", "ow"), ("oy", "oy"), ("p", "p"), ("r", "r"), ("s", "s"), ("sh", "sh"), ("t", "t"), ("th", "th"),
    ("uh", "o"), ("uw", "u"), ("v", "v"), ("w", "w"), ("y", "y"), ("z", "z"), ("zh", "zh"),
];

const STARTING_CONSONANT: &[(&str, &str)] = &[
    ("", ""), ("b", "b"), ("by", "by"), ("ch", "ch"), ("d", "d"), ("dh", "d"), ("f", "f"), ("g", "g"), ("gy", "gy"),
    ("h", "h"), ("hy", "hy"), ("j", "j"), ("k", "k"), ("ky", "ky"), ("l", "r"), ("ly", "ry"), ("m", "m"),
    ("my", "my"), ("n", "n"), ("ny", "ny"), ("ng", "n"), ("p", "p"), ("py", "py"), ("r", "rr"), ("ry", "ry"),
    ("s", "s"), ("sh", "sh"), ("t", "t"), ("ts", "ts"), ("th", "s"), ("v", "v"), ("w", "w"), ("y", "y"), ("z", "z"),
    ("zh", "sh"),
];

const SOLO_CONSONANT: &[(&str, &str)] = &[
    ("b", "ぶ"), ("by", "び"), ("ch", "ちゅ"), ("d", "ど"), ("dh", "ず"), ("f", "ふ"), ("g", "ぐ"), ("gy", "ぎ"),
    ("h", "ほ"), ("hy", "ひ"), ("j", "じゅ"), ("k", "く"), ("ky", "き"), ("l", "う"), ("ly", "り"), ("m", "む"),
    ("my", "み"), ("n", "ん"), ("ny", "に"), ("ng", "ん"), ("p", "ぷ"), ("py", "ぴ"), ("r", "う"), ("ry", "り"),
    ("s", "す"), ("sh", "しゅ"), ("t", "と"), ("ts", "つ"), ("th", "す"), ("v", "ヴ"), ("w", "う"), ("y", "い"),
    ("z", "ず"), ("zh", "しゅ"),
];

const SPECIAL_CLUSTERS: &[&str] = &["ky", "gy", "ts", "ny", "hy", "by", "py", "my", "ry", "ly"];

const ALT_CV: &[(&str, &str)] = &[
    ("si", "suli"), ("zi", "zuli"), ("ti", "teli"), ("tu", "tolu"), ("di", "deli"), ("du", "dolu"), ("hu", "holu"),
    ("yi", "i"), ("wu", "u"), ("wo", "ulo"), ("rra", "wa"), ("rri", "wi"), ("rru", "ru"), ("rre", "we"),
    ("rro", "ulo"),
];

const CONDITIONAL_ALT: &[(&str, &str)] =
    &[("ulo", "wo"), ("va", "fa"), ("vi", "fi"), ("vu", "fu"), ("ヴ", "ふ"), ("ve", "fe"), ("vo", "fo")];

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

/// `StartingConsonant[c]`; C# throws `KeyNotFoundException` for symbols missing from the table.
fn starting_consonant(consonant: &str) -> &'static str {
    lookup(STARTING_CONSONANT, consonant).unwrap_or("")
}

/// `SoloConsonant[c]`; C# throws `KeyNotFoundException` for symbols missing from the table.
fn solo_consonant(consonant: &str) -> &'static str {
    lookup(SOLO_CONSONANT, consonant).unwrap_or("")
}

pub struct SimpleVoicevoxEnToJa {
    state: SyllableBasedState,
}

impl Default for SimpleVoicevoxEnToJa {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list(VOWELS, ' ');
        state.consonants = split_list(CONSONANTS, ' ');
        SimpleVoicevoxEnToJa { state }
    }
}

pub fn simple_voicevox_en_to_ja_phonemizer() -> SyllableBasedPhonemizer<SimpleVoicevoxEnToJa> {
    SyllableBasedPhonemizer(SimpleVoicevoxEnToJa::default())
}

impl SyllableBased for SimpleVoicevoxEnToJa {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict-0_7b.txt".to_string())
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        DICTIONARY_PHONEMES_REPLACEMENT.iter().map(|(from, to)| (from.to_string(), to.to_string())).collect()
    }

    fn load_base_dictionary(&self) -> G2pRef {
        arpabet_g2p()
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        if let Some(pause) = pause_symbol(&note.lyric) {
            return Some(vec![pause.to_string()]);
        }
        let original = default_get_symbols(self, note)?;
        let split = original.into_iter().flat_map(|symbol| {
            if DIPHTHONGS.contains(&symbol.as_str()) {
                symbol.chars().map(String::from).collect()
            } else {
                vec![symbol]
            }
        });
        Some(split.collect())
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        if self.can_make_alias_extension(&syllable) {
            return vec![None];
        }
        if let Some(pause) = pause_symbol(&syllable.v) {
            return vec![Some(pause.to_string())];
        }
        let cc = merge_special_clusters(&syllable.cc, SPECIAL_CLUSTERS);
        let mut phonemes = Vec::new();

        let final_cons = cc.last().map(String::as_str).unwrap_or("");
        for consonant in cc.iter().take(cc.len().saturating_sub(1)) {
            let cons = solo_consonant(consonant);
            if self.has_oto(cons, syllable.tone) {
                phonemes.push(Some(cons.to_string()));
            }
        }

        let plain_cv = format!("{}{}", starting_consonant(final_cons), syllable.v);
        let cv = lookup(ALT_CV, &plain_cv).map(String::from).unwrap_or(plain_cv);
        let hiragana = wanakana::to_hiragana(&cv);
        if self.has_oto(&hiragana, syllable.vowel_tone) {
            phonemes.push(Some(hiragana));
        } else if let Some(parts) = lookup(EXTRA_CV, &cv) {
            phonemes.extend(parts.iter().map(|part| Some(wanakana::to_hiragana(part))));
        }
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = merge_special_clusters(&ending.cc, SPECIAL_CLUSTERS);
        let mut phonemes = Vec::new();
        for symbol in &cc {
            let solo = solo_consonant(symbol);
            if self.has_oto(solo, ending.tone) {
                phonemes.push(Some(solo.to_string()));
            } else if let Some(alt) = lookup(CONDITIONAL_ALT, solo) {
                phonemes.push(Some(alt.to_string()));
            }
        }
        phonemes
    }
}
