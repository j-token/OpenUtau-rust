//! The built-in language packs (`OpenUtau.Core.G2p.*G2p`). Each pack is loaded once and shared,
//! like the static fields of the C# classes.

use std::sync::Arc;

use once_cell::sync::Lazy;

use super::pack::{identity, lower, lower_without_tail_digits, remove_tail_digits};
use super::{G2p, G2pPack, G2pPackConfig, G2pRef};

macro_rules! data_file {
    ($name:literal) => {
        include_bytes!(concat!("../../../../../OpenUtau.Core/G2p/Data/", $name))
    };
}

const DICT_TXT: &[&str] = &["dict.txt"];

fn load(data: &[u8], config: &G2pPackConfig) -> Arc<G2pPack> {
    match G2pPack::load(data, config) {
        Ok(pack) => Arc::new(pack),
        Err(e) => panic!("embedded G2P pack is corrupt: {e:#}"),
    }
}

macro_rules! g2p_pack {
    ($(#[$doc:meta])* $fn_name:ident, $static_name:ident, $file:literal, $config:expr) => {
        static $static_name: Lazy<Arc<G2pPack>> = Lazy::new(|| load(data_file!($file), &$config));

        $(#[$doc])*
        pub fn $fn_name() -> G2pRef {
            $static_name.clone() as Arc<dyn G2p>
        }
    };
}

const ARPABET_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z",
];
const ARPABET_PHONEMES: &[&str] = &[
    "", "", "", "", "aa", "ae", "ah", "ao", "aw", "ay", "b", "ch", "d", "dh", "eh", "er", "ey", "f", "g", "hh", "ih",
    "iy", "jh", "k", "l", "m", "n", "ng", "ow", "oy", "p", "r", "s", "sh", "t", "th", "uh", "uw", "v", "w", "y", "z",
    "zh",
];
g2p_pack!(
    /// `ArpabetG2p`: English CMUdict symbols, lower case without stress digits.
    arpabet_g2p, ARPABET, "g2p-arpabet.zip",
    G2pPackConfig {
        graphemes: ARPABET_GRAPHEMES,
        phonemes: ARPABET_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: lower,
        prep_phoneme: lower_without_tail_digits,
        prep_predict: identity,
    }
);

const ARPABET_PLUS_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N",
    "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];
const ARPABET_PLUS_PHONEMES: &[&str] = &[
    "", "", "", "", "aa", "ae", "ah", "ao", "aw", "ax", "ay", "b", "ch", "d", "dh", "dr", "dx", "eh", "er", "ey", "f",
    "g", "hh", "ih", "iy", "jh", "k", "l", "m", "n", "ng", "ow", "oy", "p", "q", "r", "s", "sh", "t", "th", "tr", "uh",
    "uw", "v", "w", "y", "z", "zh",
];
g2p_pack!(
    /// `ArpabetPlusG2p`.
    arpabet_plus_g2p, ARPABET_PLUS, "g2p-arpabet-plus.zip",
    G2pPackConfig {
        graphemes: ARPABET_PLUS_GRAPHEMES,
        phonemes: ARPABET_PLUS_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: lower,
        prep_phoneme: lower_without_tail_digits,
        prep_predict: identity,
    }
);

const FILIPINO_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z", "ñ",
];
const FILIPINO_PHONEMES: &[&str] = &[
    "", "", "", "", "a", "b", "d", "dx", "dy", "e", "f", "g", "h", "hh", "i", "j", "k", "l", "m", "n", "ng", "ny", "o",
    "p", "q", "s", "sy", "t", "th", "ts", "u", "v", "w", "z",
];
g2p_pack!(
    /// `FilipinoG2p`.
    filipino_g2p, FILIPINO, "g2p-fil.zip",
    G2pPackConfig {
        graphemes: FILIPINO_GRAPHEMES,
        phonemes: FILIPINO_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: lower,
        prep_phoneme: lower_without_tail_digits,
        prep_predict: identity,
    }
);

const FRENCH_GRAPHEMES: &[&str] = &[
    "", "", "", "", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
    "s", "t", "u", "v", "w", "x", "y", "z", "à", "á", "â", "ä", "æ", "ç", "è", "é", "ê", "ë", "î", "ï", "ñ", "ô", "ö",
    "ù", "ú", "û", "ü", "ÿ",
];
const FRENCH_PHONEMES: &[&str] = &[
    "", "", "", "", "aa", "ai", "an", "au", "bb", "ch", "dd", "ee", "ei", "eu", "ff", "gg", "gn", "ii", "in", "jj",
    "kk", "ll", "mm", "nn", "oe", "on", "oo", "ou", "pp", "rr", "ss", "tt", "un", "uu", "uy", "vv", "ww", "yy", "zz",
];
g2p_pack!(
    /// `FrenchG2p`.
    french_g2p, FRENCH, "g2p-fr.zip",
    G2pPackConfig {
        graphemes: FRENCH_GRAPHEMES,
        phonemes: FRENCH_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const FRENCH_MILLEFEUILLE_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z", "é", "è", "ê", "à", "â", "î", "ô", "ù", "û", "ç", "œ", "ï", "(", ")",
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
];
const FRENCH_MILLEFEUILLE_PHONEMES: &[&str] = &[
    "", "", "", "", "ah", "eh", "ae", "ee", "oe", "ih", "oh", "oo", "ou", "uh", "en", "in", "on", "uy", "y", "w", "f",
    "k", "p", "s", "sh", "t", "h", "b", "d", "g", "l", "m", "n", "r", "v", "z", "j", "ng", "q",
];
g2p_pack!(
    /// `FrenchMillefeuilleG2p`.
    french_millefeuille_g2p, FRENCH_MILLEFEUILLE, "g2p-fr-millefeuille.zip",
    G2pPackConfig {
        graphemes: FRENCH_MILLEFEUILLE_GRAPHEMES,
        phonemes: FRENCH_MILLEFEUILLE_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const GERMAN_GRAPHEMES: &[&str] = &[
    "", "", "", "", "2", "3", "/", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
    "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "ä", "ë", "ö", "ü", "ß", "ê", "î", "ô", "á", "é", "í", "ú", "à",
    "è", "ù", "ę",
];
const GERMAN_PHONEMES: &[&str] = &[
    "", "", "", "", "aa", "ae", "ah", "ao", "aw", "ax", "ay", "b", "cc", "ch", "d", "dh", "ee", "eh", "er", "ex", "f",
    "g", "hh", "ih", "iy", "jh", "k", "l", "m", "n", "ng", "oe", "ohh", "ooh", "oy", "p", "pf", "q", "r", "rr", "s",
    "sh", "t", "th", "ts", "ue", "uh", "uw", "v", "w", "x", "y", "yy", "z", "zh",
];
g2p_pack!(
    /// `GermanG2p`.
    german_g2p, GERMAN, "g2p-de.zip",
    G2pPackConfig {
        graphemes: GERMAN_GRAPHEMES,
        phonemes: GERMAN_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const GERMAN_MARZIPAN_GRAPHEMES: &[&str] = &[
    "", "", "", "", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z", "ä", "ë", "ö", "ü", "ß",
];
const GERMAN_MARZIPAN_PHONEMES: &[&str] = &[
    "", "", "", "", "a", "er", "eh", "e", "ih", "i", "uh", "u", "oh", "o", "ueh", "ue", "oeh", "oe", "ex", "ei", "au",
    "eu", "w", "j", "p", "t", "k", "f", "s", "sh", "ch", "xh", "h", "pf", "ts", "tsh", "th", "m", "n", "ng", "b", "d",
    "g", "v", "z", "l", "r", "dsh", "zh", "rh", "rr", "rx", "dh", "q", "vf", "cl",
];
g2p_pack!(
    /// `GermanMarzipanG2p`.
    german_marzipan_g2p, GERMAN_MARZIPAN, "g2p-de-marzipan.zip",
    G2pPackConfig {
        graphemes: GERMAN_MARZIPAN_GRAPHEMES,
        phonemes: GERMAN_MARZIPAN_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const ITALIAN_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
    "s", "t", "u", "v", "w", "x", "y", "z", "à", "è", "é", "ì", "í", "ò", "ù", "ú",
];
const ITALIAN_PHONEMES: &[&str] = &[
    "", "", "", "", "a", "b", "d", "dz", "dZZ", "e", "EE", "f", "g", "i", "j", "JJ", "k", "l", "LL", "m", "n", "nf",
    "ng", "o", "OO", "p", "r", "s", "SS", "t", "ts", "tSS", "u", "v", "w", "z",
];
fn italian_phoneme(s: &str) -> String {
    remove_tail_digits(s)
}
g2p_pack!(
    /// `ItalianG2p`.
    italian_g2p, ITALIAN, "g2p-it.zip",
    G2pPackConfig {
        graphemes: ITALIAN_GRAPHEMES,
        phonemes: ITALIAN_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: italian_phoneme,
        prep_predict: identity,
    }
);

const JAPANESE_MONOPHONE_GRAPHEMES: &[&str] = &[
    "", "", "", "", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "m", "n", "o", "p", "r", "s", "t", "u",
    "v", "w", "y", "z", "あ", "い", "う", "え", "お", "ぁ", "ぃ", "ぅ", "ぇ", "ぉ", "か", "き", "く", "け", "こ", "さ",
    "し", "す", "せ", "そ", "ざ", "じ", "ず", "ぜ", "ぞ", "た", "ち", "つ", "て", "と", "だ", "ぢ", "づ", "で", "ど",
    "な", "に", "ぬ", "ね", "の", "は", "ひ", "ふ", "へ", "ほ", "ば", "び", "ぶ", "べ", "ぼ", "ぱ", "ぴ", "ぷ", "ぺ",
    "ぽ", "ま", "み", "む", "め", "も", "や", "ゆ", "よ", "ゃ", "ゅ", "ょ", "ら", "り", "る", "れ", "ろ", "わ", "を",
    "ん", "っ", "ヴ", "ゔ", "゜", "ゐ", "ゑ", "ア", "イ", "ウ", "エ", "オ", "ァ", "ィ", "ゥ", "ェ", "ォ", "カ", "キ",
    "ク", "ケ", "コ", "サ", "シ", "ス", "セ", "ソ", "ザ", "ジ", "ズ", "ゼ", "ゾ", "タ", "チ", "ツ", "テ", "ト", "ダ",
    "ヂ", "ヅ", "デ", "ド", "ナ", "ニ", "ヌ", "ネ", "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ", "バ", "ビ", "ブ", "ベ", "ボ",
    "パ", "ピ", "プ", "ペ", "ポ", "マ", "ミ", "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ャ", "ュ", "ョ", "ラ", "リ", "ル",
    "レ", "ロ", "ワ", "ヲ", "ン", "ッ", "ヰ", "ヱ", "息", "吸", "-", "R",
];
const JAPANESE_MONOPHONE_PHONEMES: &[&str] = &[
    "", "", "", "", "A", "AP", "E", "I", "N", "O", "U", "SP", "a", "b", "by", "ch", "cl", "d", "dy", "e", "f", "g",
    "gw", "gy", "h", "hy", "i", "j", "k", "kw", "ky", "m", "my", "n", "ng", "ngy", "ny", "o", "p", "py", "r", "ry", "s",
    "sh", "t", "ts", "ty", "u", "v", "w", "y", "z",
];
g2p_pack!(
    /// `JapaneseMonophoneG2p`: dictionary only; the pack ships no model, so unknown words stay unknown.
    japanese_monophone_g2p, JAPANESE_MONOPHONE, "g2p-ja-mono.zip",
    G2pPackConfig {
        graphemes: JAPANESE_MONOPHONE_GRAPHEMES,
        phonemes: JAPANESE_MONOPHONE_PHONEMES,
        dict_files: &["hiragana.txt", "katakana.txt", "romaji.txt", "special.txt"],
        has_model: false,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const KOREAN_GRAPHEMES: &[&str] = &[
    "", "", "", "", "ㄱ", "ㄲ", "ㄳ", "ㄴ", "ㄵ", "ㄶ", "ㄷ", "ㄸ", "ㄹ", "ㄺ", "ㄻ", "ㄼ", "ㄾ", "ㅀ", "ㅁ", "ㅂ",
    "ㅃ", "ㅄ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅉ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ", "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ",
    "ㅖ", "ㅗ", "ㅘ", "ㅙ", "ㅚ", "ㅛ", "ㅜ", "ㅝ", "ㅞ", "ㅟ", "ㅠ", "ㅡ", "ㅢ", "ㅣ",
];
const KOREAN_PHONEMES: &[&str] = &[
    "", "", "", "", "K", "L", "M", "N", "NG", "P", "T", "a", "b", "ch", "d", "e", "eo", "eu", "g", "h", "i", "j", "jj",
    "k", "kk", "m", "n", "o", "p", "pp", "r", "s", "ss", "t", "tt", "u", "w", "y",
];
g2p_pack!(
    /// `KoreanG2p`: predictions run on compatibility jamo.
    korean_g2p, KOREAN, "g2p-ko.zip",
    G2pPackConfig {
        graphemes: KOREAN_GRAPHEMES,
        phonemes: KOREAN_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: lower,
        prep_phoneme: lower_without_tail_digits,
        prep_predict: divide_hangeul_word,
    }
);

const ONSET: &[char] = &['ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];
const NUCLEUS: &[char] = &[
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ',
    'ㅣ',
];
/// Index 0 is a space for "no final consonant"; it is not in the grapheme vocabulary, so encoding drops it.
const CODA: &[char] = &[
    ' ', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ',
    'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];

/// `KoreanG2p.TryDivideHangeul`: a precomposed syllable as onset, nucleus and coda jamo.
pub fn try_divide_hangeul(c: char) -> Option<String> {
    let code = c as u32;
    if !(0xAC00..=0xD79F).contains(&code) {
        return None;
    }
    let code = code - 0xAC00;
    let coda = code % 28;
    let code = code / 28;
    let nucleus = code % 21;
    let onset = code / 21;
    Some([ONSET[onset as usize], NUCLEUS[nucleus as usize], CODA[coda as usize]].iter().collect())
}

fn divide_hangeul_word(word: &str) -> String {
    word.chars().map(|c| try_divide_hangeul(c).unwrap_or_else(|| c.to_string())).collect()
}

const PORTUGUESE_GRAPHEMES: &[&str] = &[
    "", "", "", "", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
    "s", "t", "u", "v", "w", "x", "y", "z", "à", "á", "â", "ã", "ç", "è", "é", "ê", "í", "î", "ó", "ô", "õ", "ú", "û",
    "ü",
];
const PORTUGUESE_PHONEMES: &[&str] = &[
    "", "", "", "", "E", "J", "L", "O", "R", "S", "X", "Z", "a", "a~", "b", "d", "dZ", "e", "e~", "f", "g", "i", "i~",
    "j", "j~", "k", "l", "m", "n", "o", "o~", "p", "r", "s", "t", "tS", "u", "u~", "v", "w", "w~", "z",
];
g2p_pack!(
    /// `PortugueseG2p`.
    portuguese_g2p, PORTUGUESE, "g2p-pt.zip",
    G2pPackConfig {
        graphemes: PORTUGUESE_GRAPHEMES,
        phonemes: PORTUGUESE_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const RUSSIAN_GRAPHEMES: &[&str] = &[
    "", "", "", "", "-", "а", "б", "в", "г", "д", "е", "ж", "з", "и", "й", "к", "л", "м", "н", "о", "п", "р", "с",
    "т", "у", "ф", "х", "ц", "ч", "ш", "щ", "ъ", "ы", "ь", "э", "ю", "я", "ё",
];
const RUSSIAN_PHONEMES: &[&str] = &[
    "", "", "", "", "a", "aa", "ay", "b", "bb", "c", "ch", "d", "dd", "ee", "f", "ff", "g", "gg", "h", "hh", "i", "ii",
    "j", "ja", "je", "jo", "ju", "k", "kk", "l", "ll", "m", "mm", "n", "nn", "oo", "p", "pp", "r", "rr", "s", "sch",
    "sh", "ss", "t", "tt", "u", "uj", "uu", "v", "vv", "y", "yy", "z", "zh", "zz",
];
g2p_pack!(
    /// `RussianG2p`.
    russian_g2p, RUSSIAN, "g2p-ru.zip",
    G2pPackConfig {
        graphemes: RUSSIAN_GRAPHEMES,
        phonemes: RUSSIAN_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const SPANISH_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "-", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w", "x", "y", "z", "Á", "É", "Í", "Ó", "Ú", "á", "ã", "é", "ë", "ê", "í", "ñ", "ó", "ú",
    "ü",
];
const SPANISH_PHONEMES: &[&str] = &[
    "", "", "", "", "a", "b", "B", "ch", "d", "D", "e", "f", "g", "G", "gn", "i", "I", "k", "l", "ll", "m", "n", "o",
    "p", "r", "rr", "s", "t", "u", "U", "w", "x", "y", "Y", "z",
];
g2p_pack!(
    /// `SpanishG2p`.
    spanish_g2p, SPANISH, "g2p-es.zip",
    G2pPackConfig {
        graphemes: SPANISH_GRAPHEMES,
        phonemes: SPANISH_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: lower,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

const UKRAINIAN_GRAPHEMES: &[&str] = &[
    "", "", "", "", "'", "а", "б", "в", "г", "д", "е", "ж", "з", "и", "й", "к", "л", "м", "н", "о", "п", "р", "с",
    "т", "у", "ф", "х", "ц", "ч", "ш", "щ", "ь", "ю", "я", "є", "і", "ї", "ґ",
];
const UKRAINIAN_PHONEMES: &[&str] = &[
    "", "", "", "", "a", "b", "bj", "c", "ch", "cj", "d", "dj", "e", "f", "fj", "g", "gh", "ghj", "gj", "h", "hj", "i",
    "j", "k", "kj", "l", "lj", "m", "mj", "n", "nj", "o", "p", "pj", "r", "rj", "s", "sh", "shj", "sj", "t", "tj", "u",
    "v", "vj", "y", "z", "zh", "zhj", "zj",
];
g2p_pack!(
    /// `UkrainianG2p`.
    ukrainian_g2p, UKRAINIAN, "g2p-uk.zip",
    G2pPackConfig {
        graphemes: UKRAINIAN_GRAPHEMES,
        phonemes: UKRAINIAN_PHONEMES,
        dict_files: DICT_TXT,
        has_model: true,
        prep_grapheme: identity,
        prep_phoneme: identity,
        prep_predict: identity,
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    fn query(g2p: &G2pRef, word: &str) -> Option<String> {
        g2p.query(word).map(|p| p.join(" "))
    }

    #[test]
    fn arpabet_g2p_queries_dictionary_and_model() {
        let g2p = arpabet_g2p();

        assert_eq!(query(&g2p, ""), None);
        assert_eq!(query(&g2p, ","), None);
        assert_eq!(query(&g2p, "-"), None);
        assert_eq!(query(&g2p, "vocal").as_deref(), Some("v ow k ah l"));
        assert_eq!(query(&g2p, "%v,oca l").as_deref(), Some("v ow k ah l"));
        assert_eq!(query(&g2p, "voooo").as_deref(), Some("v uw ow"));
        assert_eq!(query(&g2p, "meeee").as_deref(), Some("m iy"));
    }

    #[test]
    fn russian_g2p_queries_dictionary_and_model() {
        let g2p = russian_g2p();

        assert_eq!(query(&g2p, ""), None);
        assert_eq!(query(&g2p, ","), None);
        assert_eq!(query(&g2p, "-"), None);
        assert_eq!(query(&g2p, "невежда").as_deref(), Some("nn i vv je zh d ay"));
        assert_eq!(query(&g2p, "?нев,.еж да ").as_deref(), Some("nn i vv je zh d ay"));
        assert_eq!(query(&g2p, "нененене").as_deref(), Some("nn i nn i nn i nn i"));
        assert_eq!(query(&g2p, "дададада").as_deref(), Some("d ay d ay d a d aa"));
    }

    #[test]
    fn portuguese_g2p_queries_dictionary_and_model() {
        let g2p = portuguese_g2p();

        assert_eq!(query(&g2p, ""), None);
        assert_eq!(query(&g2p, ","), None);
        assert_eq!(query(&g2p, "-"), None);
        assert_eq!(query(&g2p, "inverness").as_deref(), Some("i~ v e R n e s"));
        assert_eq!(query(&g2p, "inve  rn,.ess").as_deref(), Some("i~ v e R n e s"));
        assert_eq!(query(&g2p, "pírímítí").as_deref(), Some("p i r i m i tS i"));
    }

    #[test]
    fn arpabet_plus_g2p_queries_dictionary_and_model() {
        let g2p = arpabet_plus_g2p();

        assert_eq!(query(&g2p, ""), None);
        assert_eq!(query(&g2p, ","), None);
        assert_eq!(query(&g2p, "-"), None);
        assert_eq!(query(&g2p, "floptropica").as_deref(), Some("f l aa p tr aa p ih k ax"));
        assert_eq!(query(&g2p, "%fl,optro pica").as_deref(), Some("f l aa p tr aa p ih k ax"));
        assert_eq!(query(&g2p, "slayed").as_deref(), Some("s l ey d"));
        assert_eq!(query(&g2p, "direction").as_deref(), Some("d er eh k sh ax n"));
    }

    #[test]
    fn korean_syllable_divides_into_jamo_with_space_for_missing_coda() {
        assert_eq!(try_divide_hangeul('가').as_deref(), Some("ㄱㅏ "));
        assert_eq!(try_divide_hangeul('한').as_deref(), Some("ㅎㅏㄴ"));
        assert_eq!(try_divide_hangeul('a'), None);
    }

    #[test]
    fn other_packs_load() {
        for (name, g2p, symbol) in [
            ("fil", filipino_g2p(), "a"),
            ("fr", french_g2p(), "aa"),
            ("fr-millefeuille", french_millefeuille_g2p(), "ah"),
            ("de", german_g2p(), "aa"),
            ("de-marzipan", german_marzipan_g2p(), "a"),
            ("it", italian_g2p(), "a"),
            ("ja-mono", japanese_monophone_g2p(), "a"),
            ("es", spanish_g2p(), "a"),
            ("uk", ukrainian_g2p(), "a"),
        ] {
            assert!(g2p.is_valid_symbol(symbol), "{name} lacks {symbol}");
        }
    }

    #[test]
    fn korean_pack_declares_no_symbols_because_phones_use_padded_columns() {
        assert!(!korean_g2p().is_valid_symbol("a"));
    }
}
