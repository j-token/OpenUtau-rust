//! The rule-based G2Ps and the kana romanization that only the DiffSinger phonemizers use:
//! `DiffSingerFinnishPhonemizerG2p`, `RuleBasedFilipinoG2p` and `Kana.KanaToRomaji` (csharp-kana).

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_phonemizers::g2p::G2p;
use openutau_phonemizers::util::{to_lower_invariant, to_upper_invariant};
use regex::Regex;

const FINNISH_PHONEMES: &[&str] = &[
    "a", "e", "i", "o", "u", "y", "ae", "oe", "ng", "sh", "m", "n", "p", "t", "d", "k", "s", "h", "v", "l", "j", "r", "f",
    "b", "g", "z",
];
/// Long forms of these consonants are a glottal stop before the consonant.
const FINNISH_SPECIAL_DOUBLES: &[&str] = &["p", "t", "d", "k", "b", "g"];
const FINNISH_VOWELS: &[&str] = &["a", "e", "i", "o", "u", "y", "ae", "oe"];

pub struct FinnishG2p;

impl FinnishG2p {
    fn count_matches(phoneme_part: &str) -> usize {
        FINNISH_PHONEMES.iter().filter(|p| p.starts_with(phoneme_part)).count()
    }

    /// Greedy prefix matching of the letters against the phoneme table. Letters that start no
    /// phoneme are dropped.
    fn predict(grapheme: &str) -> Option<Vec<String>> {
        let last_index = grapheme.chars().count() - 1;
        let mut phonemes = Vec::new();
        let mut phoneme_part = String::new();
        for (index, c) in grapheme.chars().enumerate() {
            if !phoneme_part.is_empty()
                && Self::count_matches(&phoneme_part) > 1
                && Self::count_matches(&format!("{phoneme_part}{c}")) == 0
            {
                phonemes.push(std::mem::take(&mut phoneme_part));
            }

            // A and O are the UTAU spellings of ä and ö.
            match c {
                'A' | 'ä' => phoneme_part.push_str("ae"),
                'O' | 'ö' => phoneme_part.push_str("oe"),
                _ => phoneme_part.push(c),
            }

            if !phoneme_part.is_empty() && index >= last_index && Self::count_matches(&phoneme_part) > 0 {
                phonemes.push(std::mem::take(&mut phoneme_part));
            }

            match Self::count_matches(&phoneme_part) {
                0 => phoneme_part.clear(),
                1 => phonemes.push(std::mem::take(&mut phoneme_part)),
                _ => {}
            }
        }

        let mut final_phonemes = Vec::with_capacity(phonemes.len());
        let mut index = 0;
        while index < phonemes.len() {
            let is_long_special = FINNISH_SPECIAL_DOUBLES.contains(&phonemes[index].as_str())
                && index + 1 < phonemes.len()
                && phonemes[index] == phonemes[index + 1];
            if is_long_special {
                final_phonemes.push("q".to_string());
                index += 1;
            }
            final_phonemes.push(phonemes[index].clone());
            index += 1;
        }
        (!final_phonemes.is_empty()).then_some(final_phonemes)
    }
}

impl G2p for FinnishG2p {
    fn is_valid_symbol(&self, symbol: &str) -> bool {
        FINNISH_PHONEMES.contains(&symbol)
    }

    fn is_vowel(&self, symbol: &str) -> bool {
        FINNISH_VOWELS.contains(&symbol)
    }

    fn is_glide(&self, _symbol: &str) -> bool {
        false
    }

    fn query(&self, grapheme: &str) -> Option<Vec<String>> {
        if grapheme.is_empty() {
            return None;
        }
        Self::predict(grapheme)
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        Some(hint.split(separator).filter(|s| FINNISH_PHONEMES.contains(s)).map(String::from).collect())
    }
}

const FILIPINO_PHONEMES: &[&str] = &[
    "m", "n", "ng", "p", "t", "ty", "k", "q", "b", "d", "dy", "g", "s", "sy", "h", "l", "y", "Y", "w", "W", "r", "vf", "a",
    "e", "i", "o", "u",
];
const FILIPINO_GLIDES: &[&str] = &["w", "y"];
const FILIPINO_VOWELS: &[&str] = &["a", "e", "i", "o", "u"];

/// .NET `$` also matches before a final line break.
static ALL_PUNCT: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\p{P}\n?$").unwrap());

pub struct RuleBasedFilipinoG2p;

impl RuleBasedFilipinoG2p {
    fn is_glide(symbol: &str) -> bool {
        FILIPINO_GLIDES.contains(&symbol)
    }

    fn is_vowel(symbol: &str) -> bool {
        FILIPINO_VOWELS.contains(&symbol)
    }

    fn is_consonant(symbol: &str) -> bool {
        symbol != "|" && !Self::is_vowel(symbol)
    }

    fn predict(grapheme: &str) -> Option<Vec<String>> {
        let grapheme = match to_lower_invariant(grapheme).as_str() {
            "mga" => "manga".to_string(),
            "ng" => "nang".to_string(),
            other => other.to_string(),
        };
        let mut phonemes: Vec<String> = Vec::new();
        for c in grapheme.chars() {
            let prev = phonemes.last().cloned().unwrap_or_default();
            match c {
                'a' | 'o' | 'u' => {
                    if prev == "c" {
                        *phonemes.last_mut().unwrap() = "k".into();
                    } else if Self::is_vowel(&prev) {
                        phonemes.push("q".into());
                    }
                    phonemes.push(c.to_string());
                }
                'e' => {
                    if prev == "c" {
                        *phonemes.last_mut().unwrap() = "s".into();
                    } else if Self::is_vowel(&prev) {
                        phonemes.push("q".into());
                    }
                    phonemes.push("e".into());
                }
                // A soft c before i takes the place of the vowel.
                'i' => {
                    if prev == "c" {
                        *phonemes.last_mut().unwrap() = "sy".into();
                    } else {
                        if Self::is_vowel(&prev) {
                            phonemes.push("q".into());
                        }
                        phonemes.push("i".into());
                    }
                }
                'f' => phonemes.push("p".into()),
                'g' => {
                    if prev == "n" {
                        *phonemes.last_mut().unwrap() = "ng".into();
                    } else {
                        phonemes.push("g".into());
                    }
                }
                'h' => match prev.as_str() {
                    "c" => *phonemes.last_mut().unwrap() = "ty".into(),
                    "s" => *phonemes.last_mut().unwrap() = "sy".into(),
                    _ => phonemes.push("h".into()),
                },
                'j' => phonemes.push("dy".into()),
                'ñ' => {
                    phonemes.push("n".into());
                    phonemes.push("y".into());
                }
                's' => {
                    if prev == "t" {
                        *phonemes.last_mut().unwrap() = "ty".into();
                    } else {
                        phonemes.push("s".into());
                    }
                }
                'y' => {
                    if prev == "t" || prev == "d" || prev == "s" {
                        *phonemes.last_mut().unwrap() = format!("{prev}y");
                    } else {
                        phonemes.push("y".into());
                    }
                }
                'z' => phonemes.push("s".into()),
                '-' => phonemes.push("q".into()),
                '\'' => phonemes.push("vf".into()),
                _ => phonemes.push(c.to_string()),
            }
        }

        for i in 1..phonemes.len().saturating_sub(1) {
            let (prev, curr, next) = (&phonemes[i - 1], &phonemes[i], &phonemes[i + 1]);
            let glide_or_coda = match curr.as_str() {
                "u" if Self::is_consonant(prev) && Self::is_vowel(next) => Some("w"),
                "i" if Self::is_consonant(prev) && Self::is_vowel(next) => Some("y"),
                "w" if Self::is_vowel(prev) && Self::is_consonant(next) => Some("W"),
                "y" if Self::is_vowel(prev) && Self::is_consonant(next) => Some("Y"),
                _ => None,
            };
            if let Some(symbol) = glide_or_coda {
                phonemes[i] = symbol.into();
            }
        }

        let count = phonemes.len();
        if count >= 2 && Self::is_vowel(&phonemes[count - 2]) && Self::is_glide(&phonemes[count - 1]) {
            phonemes[count - 1] = to_upper_invariant(&phonemes[count - 1]);
        }

        let filtered: Vec<String> = phonemes.into_iter().filter(|p| FILIPINO_PHONEMES.contains(&p.as_str())).collect();
        (!filtered.is_empty()).then_some(filtered)
    }
}

impl G2p for RuleBasedFilipinoG2p {
    fn is_valid_symbol(&self, symbol: &str) -> bool {
        FILIPINO_PHONEMES.contains(&symbol)
    }

    fn is_vowel(&self, symbol: &str) -> bool {
        Self::is_vowel(symbol)
    }

    fn is_glide(&self, symbol: &str) -> bool {
        Self::is_glide(symbol)
    }

    fn query(&self, grapheme: &str) -> Option<Vec<String>> {
        if grapheme.is_empty() || ALL_PUNCT.is_match(grapheme) {
            return None;
        }
        Self::predict(grapheme)
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        Some(hint.split(separator).filter(|s| FILIPINO_PHONEMES.contains(s)).map(String::from).collect())
    }
}

/// The csharp-kana 1.0.2 dictionary: every lyric it accepts as kana, in hiragana, and its romaji.
const KANA_ROMAJI: &[(&str, &str)] = &[
    ("あ", "a"), ("い", "i"), ("いぇ", "ye"), ("う", "u"), ("うぁ", "wa"), ("うぃ", "wi"), ("うぇ", "we"), ("うぉ", "wo"),
    ("え", "e"), ("お", "o"), ("か", "ka"), ("が", "ga"), ("き", "ki"), ("きぇ", "kye"), ("きゃ", "kya"), ("きゅ", "kyu"),
    ("きょ", "kyo"), ("ぎ", "gi"), ("ぎぇ", "gye"), ("ぎゃ", "gya"), ("ぎゅ", "gyu"), ("ぎょ", "gyo"), ("く", "ku"),
    ("くぁ", "kwa"), ("くぃ", "kwi"), ("くぇ", "kwe"), ("くぉ", "kwo"), ("ぐ", "gu"), ("ぐぁ", "gwa"), ("ぐぃ", "gwi"),
    ("ぐぇ", "gwe"), ("ぐぉ", "gwo"), ("け", "ke"), ("げ", "ge"), ("こ", "ko"), ("ご", "go"), ("さ", "sa"), ("ざ", "za"),
    ("し", "shi"), ("しぇ", "she"), ("しゃ", "sha"), ("しゅ", "shu"), ("しょ", "sho"), ("じ", "ji"), ("じぇ", "je"),
    ("じゃ", "ja"), ("じゅ", "ju"), ("じょ", "jo"), ("す", "su"), ("すぁ", "swa"), ("すぃ", "swi"), ("すぇ", "swe"),
    ("すぉ", "swo"), ("ず", "zu"), ("ずぁ", "zwa"), ("ずぃ", "zwi"), ("ずぇ", "zwe"), ("ずぉ", "zwo"), ("せ", "se"),
    ("ぜ", "ze"), ("そ", "so"), ("ぞ", "zo"), ("た", "ta"), ("だ", "da"), ("ち", "chi"), ("ちぇ", "che"), ("ちゃ", "cha"),
    ("ちゅ", "chu"), ("ちょ", "cho"), ("ぢ", "ji"), ("っ", "cl"), ("つ", "tsu"), ("つぁ", "tsa"), ("つぃ", "tsi"),
    ("つぇ", "tse"), ("つぉ", "tso"), ("づ", "zu"), ("て", "te"), ("てぃ", "ti"), ("てゅ", "tyu"), ("で", "de"),
    ("でぃ", "di"), ("でゅ", "dyu"), ("と", "to"), ("とぅ", "tu"), ("ど", "do"), ("どぅ", "du"), ("な", "na"), ("に", "ni"),
    ("にぇ", "nye"), ("にゃ", "nya"), ("にゅ", "nyu"), ("にょ", "nyo"), ("ぬ", "nu"), ("ぬぁ", "nwa"), ("ぬぃ", "nwi"),
    ("ぬぇ", "nwe"), ("ぬぉ", "nwo"), ("ね", "ne"), ("の", "no"), ("は", "ha"), ("ば", "ba"), ("ぱ", "pa"), ("ひ", "hi"),
    ("ひぇ", "hye"), ("ひゃ", "hya"), ("ひゅ", "hyu"), ("ひょ", "hyo"), ("び", "bi"), ("びぇ", "bye"), ("びゃ", "bya"),
    ("びゅ", "byu"), ("びょ", "byo"), ("ぴ", "pi"), ("ぴぇ", "pye"), ("ぴゃ", "pya"), ("ぴゅ", "pyu"), ("ぴょ", "pyo"),
    ("ふ", "fu"), ("ふぁ", "fa"), ("ふぃ", "fi"), ("ふぇ", "fe"), ("ふぉ", "fo"), ("ぶ", "bu"), ("ぶぁ", "bwa"),
    ("ぶぃ", "bwi"), ("ぶぇ", "bwe"), ("ぶぉ", "bwo"), ("ぷ", "pu"), ("ぷぁ", "pwa"), ("ぷぃ", "pwi"), ("ぷぇ", "pwe"),
    ("ぷぉ", "pwo"), ("へ", "he"), ("べ", "be"), ("ぺ", "pe"), ("ほ", "ho"), ("ぼ", "bo"), ("ぽ", "po"), ("ま", "ma"),
    ("み", "mi"), ("みぇ", "mye"), ("みゃ", "mya"), ("みゅ", "myu"), ("みょ", "myo"), ("む", "mu"), ("むぁ", "mwa"),
    ("むぃ", "mwi"), ("むぇ", "mwe"), ("むぉ", "mwo"), ("め", "me"), ("も", "mo"), ("や", "ya"), ("ゆ", "yu"), ("よ", "yo"),
    ("ら", "ra"), ("り", "ri"), ("りぇ", "rye"), ("りゃ", "rya"), ("りゅ", "ryu"), ("りょ", "ryo"), ("る", "ru"),
    ("るぁ", "rwa"), ("るぃ", "rwi"), ("るぇ", "rwe"), ("るぉ", "rwo"), ("れ", "re"), ("ろ", "ro"), ("わ", "wa"), ("を", "o"),
    ("ん", "n"), ("ゔ", "vu"), ("ゔぁ", "va"), ("ゔぃ", "vi"), ("ゔぇ", "ve"), ("ゔぉ", "vo"),
];

static KANA_TO_ROMAJI: Lazy<HashMap<&str, &str>> = Lazy::new(|| KANA_ROMAJI.iter().copied().collect());

/// csharp-kana looks katakana up as hiragana: the whole katakana block shifts down by 0x60.
fn to_hiragana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{30A0}'..='\u{30FF}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// `DiffSingerJapanesePhonemizer.Romanize`: a lyric that is one kana syllable becomes romaji,
/// except that hiragana ん becomes the moraic "N". Other lyrics are kept.
pub fn romanize_kana(lyrics: &[String]) -> Vec<String> {
    lyrics
        .iter()
        .map(|lyric| match KANA_TO_ROMAJI.get(to_hiragana(lyric).as_str()) {
            Some(_) if lyric == "ん" => "N".to_string(),
            Some(romaji) => romaji.to_string(),
            None => lyric.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(g2p: &dyn G2p, grapheme: &str) -> Option<String> {
        g2p.query(grapheme).map(|phonemes| phonemes.join(" "))
    }

    #[test]
    fn finnish_long_stops_become_a_glottal_stop_and_the_consonant() {
        assert_eq!(query(&FinnishG2p, "tyttö").as_deref(), Some("t y q t oe"));
        assert_eq!(query(&FinnishG2p, "shakki").as_deref(), Some("sh a q k i"));
    }

    #[test]
    fn finnish_long_continuants_stay_doubled() {
        assert_eq!(query(&FinnishG2p, "kissa").as_deref(), Some("k i s s a"));
    }

    #[test]
    fn finnish_umlauts_and_their_utau_capitals_map_to_ae_and_oe() {
        assert_eq!(query(&FinnishG2p, "hääyö").as_deref(), Some("h ae ae y oe"));
        assert_eq!(query(&FinnishG2p, "Aiti").as_deref(), Some("ae i t i"));
        assert_eq!(query(&FinnishG2p, "kengät").as_deref(), Some("k e ng ae t"));
    }

    #[test]
    fn finnish_prefix_letters_split_before_a_letter_that_continues_no_phoneme() {
        assert_eq!(query(&FinnishG2p, "sanka").as_deref(), Some("s a n k a"));
        assert_eq!(query(&FinnishG2p, "nga").as_deref(), Some("ng a"));
    }

    #[test]
    fn finnish_without_known_letters_or_empty_is_unknown() {
        assert_eq!(query(&FinnishG2p, "x"), None);
        assert_eq!(query(&FinnishG2p, ""), None);
    }

    #[test]
    fn filipino_abbreviations_expand() {
        assert_eq!(query(&RuleBasedFilipinoG2p, "mga").as_deref(), Some("m a ng a"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "ng").as_deref(), Some("n a ng"));
    }

    #[test]
    fn filipino_final_glides_become_codas() {
        assert_eq!(query(&RuleBasedFilipinoG2p, "bahay").as_deref(), Some("b a h a Y"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "araw").as_deref(), Some("a r a W"));
    }

    #[test]
    fn filipino_vowel_hiatus_takes_a_glottal_stop() {
        assert_eq!(query(&RuleBasedFilipinoG2p, "kaibigan").as_deref(), Some("k a q i b i g a n"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "pag-ibig").as_deref(), Some("p a g q i b i g"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "o'o").as_deref(), Some("o vf o"));
    }

    #[test]
    fn filipino_spanish_spellings_are_respelled() {
        assert_eq!(query(&RuleBasedFilipinoG2p, "cielo").as_deref(), Some("sy e l o"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "chico").as_deref(), Some("ty i k o"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "niño").as_deref(), Some("n i n y o"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "tsinelas").as_deref(), Some("ty i n e l a s"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "ziper").as_deref(), Some("s i p e r"));
        assert_eq!(query(&RuleBasedFilipinoG2p, "Puno").as_deref(), Some("p u n o"));
    }

    #[test]
    fn filipino_punctuation_and_empty_are_unknown() {
        assert_eq!(query(&RuleBasedFilipinoG2p, "!"), None);
        assert_eq!(query(&RuleBasedFilipinoG2p, ""), None);
    }

    #[test]
    fn kana_lyrics_become_romaji_and_others_are_kept() {
        let lyrics: Vec<String> = ["か", "きゃ", "っ", "カ", "キゃ", "ヴぁ", "ン", "ん", "かき", "ー", "ぁ", "ゐ", "a"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let romanized = romanize_kana(&lyrics);

        assert_eq!(romanized, ["ka", "kya", "cl", "ka", "kya", "va", "n", "N", "かき", "ー", "ぁ", "ゐ", "a"]);
    }
}
