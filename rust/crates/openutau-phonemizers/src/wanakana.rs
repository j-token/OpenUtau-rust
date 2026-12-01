//! `WanaKana.ToHiragana` and `WanaKana.ToRomaji` from WanaKanaNet 1.0.0 (a port of wanakana 4) with
//! default options. The conversion tables follow WanaKanaNet where it differs from wanakana 4.

use std::collections::BTreeMap;

use once_cell::sync::Lazy;

#[derive(Clone, Default)]
struct Node {
    value: Option<String>,
    children: BTreeMap<char, Node>,
}

impl Node {
    fn subtree(&mut self, path: &str) -> &mut Node {
        path.chars().fold(self, |node, c| node.children.entry(c).or_default())
    }

    fn set(&mut self, path: &str, value: impl Into<String>) {
        self.subtree(path).value = Some(value.into());
    }

    fn value_of(&self, path: &str) -> &str {
        let mut node = self;
        for c in path.chars() {
            node = &node.children[&c];
        }
        node.value.as_deref().expect("mapped kana")
    }

    fn map_values(&self, f: &impl Fn(&str) -> String) -> Node {
        Node {
            value: self.value.as_deref().map(f),
            children: self.children.iter().map(|(c, child)| (*c, child.map_values(f))).collect(),
        }
    }
}

fn split_last(s: &str) -> (&str, char) {
    let last = s.chars().next_back().expect("non-empty romaji");
    (&s[..s.len() - last.len_utf8()], last)
}

const VOWELS: [char; 5] = ['a', 'i', 'u', 'e', 'o'];

const BASIC_KUNREI: [(&str, [&str; 5]); 16] = [
    ("", ["あ", "い", "う", "え", "お"]),
    ("k", ["か", "き", "く", "け", "こ"]),
    ("s", ["さ", "し", "す", "せ", "そ"]),
    ("t", ["た", "ち", "つ", "て", "と"]),
    ("n", ["な", "に", "ぬ", "ね", "の"]),
    ("h", ["は", "ひ", "ふ", "へ", "ほ"]),
    ("m", ["ま", "み", "む", "め", "も"]),
    ("y", ["や", "", "ゆ", "", "よ"]),
    ("r", ["ら", "り", "る", "れ", "ろ"]),
    ("w", ["わ", "ゐ", "", "ゑ", "を"]),
    ("g", ["が", "ぎ", "ぐ", "げ", "ご"]),
    ("z", ["ざ", "じ", "ず", "ぜ", "ぞ"]),
    ("d", ["だ", "ぢ", "づ", "で", "ど"]),
    ("b", ["ば", "び", "ぶ", "べ", "ぼ"]),
    ("p", ["ぱ", "ぴ", "ぷ", "ぺ", "ぽ"]),
    ("v", ["ゔぁ", "ゔぃ", "ゔ", "ゔぇ", "ゔぉ"]),
];

const SPECIAL_SYMBOLS: [(&str, &str); 18] = [
    (".", "。"),
    (",", "、"),
    (":", "："),
    ("/", "・"),
    ("!", "！"),
    ("?", "？"),
    ("~", "〜"),
    ("-", "ー"),
    ("‘", "「"),
    ("’", "」"),
    ("“", "『"),
    ("”", "』"),
    ("[", "［"),
    ("]", "］"),
    ("(", "（"),
    (")", "）"),
    ("{", "｛"),
    ("}", "｝"),
];

const CONSONANTS: [(&str, &str); 15] = [
    ("k", "き"),
    ("s", "し"),
    ("t", "ち"),
    ("n", "に"),
    ("h", "ひ"),
    ("m", "み"),
    ("r", "り"),
    ("g", "ぎ"),
    ("z", "じ"),
    ("d", "ぢ"),
    ("b", "び"),
    ("p", "ぴ"),
    ("v", "ゔ"),
    ("q", "く"),
    ("f", "ふ"),
];
const SMALL_Y: [(&str, &str); 5] = [("ya", "ゃ"), ("yi", "ぃ"), ("yu", "ゅ"), ("ye", "ぇ"), ("yo", "ょ")];
const SMALL_VOWELS: [(&str, &str); 5] = [("a", "ぁ"), ("i", "ぃ"), ("u", "ぅ"), ("e", "ぇ"), ("o", "ぉ")];

/// Spellings that behave exactly like another spelling.
const ALIASES: [(&str, &str); 12] = [
    ("sh", "sy"),
    ("ch", "ty"),
    ("cy", "ty"),
    ("chy", "ty"),
    ("shy", "sy"),
    ("j", "zy"),
    ("jy", "zy"),
    ("shi", "si"),
    ("chi", "ti"),
    ("tsu", "tu"),
    ("ji", "zi"),
    ("fu", "hu"),
];

const SMALL_LETTERS: [(&str, &str); 14] = [
    ("tu", "っ"),
    ("wa", "ゎ"),
    ("ka", "ヵ"),
    ("ke", "ヶ"),
    ("a", "ぁ"),
    ("i", "ぃ"),
    ("u", "ぅ"),
    ("e", "ぇ"),
    ("o", "ぉ"),
    ("ya", "ゃ"),
    ("yi", "ぃ"),
    ("yu", "ゅ"),
    ("ye", "ぇ"),
    ("yo", "ょ"),
];

const SPECIAL_CASES: [(&str, &str); 13] = [
    ("yi", "い"),
    ("wu", "う"),
    ("ye", "いぇ"),
    ("wi", "うぃ"),
    ("we", "うぇ"),
    ("kwa", "くぁ"),
    ("whu", "う"),
    ("tha", "てゃ"),
    ("thu", "てゅ"),
    ("tho", "てょ"),
    ("dha", "でゃ"),
    ("dhu", "でゅ"),
    ("dho", "でょ"),
];

/// WanaKanaNet leaves out wanakana's `kw`, so only `kwa` (a special case) exists.
const AIUEO_CONSTRUCTIONS: [(&str, &str); 12] = [
    ("wh", "う"),
    ("qw", "く"),
    ("q", "く"),
    ("gw", "ぐ"),
    ("sw", "す"),
    ("ts", "つ"),
    ("th", "て"),
    ("tw", "と"),
    ("dh", "で"),
    ("dw", "ど"),
    ("fw", "ふ"),
    ("f", "ふ"),
];

/// Other spellings of `romaji` reached through an alias or through c standing for k.
fn alternatives(romaji: &str) -> Vec<String> {
    ALIASES
        .iter()
        .copied()
        .chain(std::iter::once(("c", "k")))
        .filter(|(_, target)| romaji.starts_with(target))
        .map(|(alias, target)| romaji.replacen(target, alias, 1))
        .collect()
}

fn create_romaji_to_kana_map() -> Node {
    let mut tree = Node::default();
    for (consonant, kana) in BASIC_KUNREI {
        for (vowel, kana) in VOWELS.iter().zip(kana).filter(|(_, k)| !k.is_empty()) {
            tree.set(&format!("{consonant}{vowel}"), kana);
        }
    }
    for (consonant, y_kana) in CONSONANTS {
        for (romaji, kana) in SMALL_Y {
            tree.set(&format!("{consonant}{romaji}"), format!("{y_kana}{kana}"));
        }
    }
    for (symbol, kana) in SPECIAL_SYMBOLS {
        tree.set(symbol, kana);
    }
    for (consonant, kana) in AIUEO_CONSTRUCTIONS {
        for (vowel, small) in SMALL_VOWELS {
            tree.set(&format!("{consonant}{vowel}"), format!("{kana}{small}"));
        }
    }
    for n in ["n", "n'", "xn"] {
        tree.set(n, "ん");
    }
    let k = tree.children[&'k'].clone();
    tree.children.insert('c', k);

    for (spelling, target) in ALIASES {
        let copy = tree.subtree(target).clone();
        let (parent, last) = split_last(spelling);
        tree.subtree(parent).children.insert(last, copy);
    }

    for (romaji, kana) in SMALL_LETTERS {
        tree.set(&format!("x{romaji}"), kana);
        let x_subtree = tree.subtree(&format!("x{romaji}")).clone();
        let (parent, last) = split_last(romaji);
        tree.subtree(&format!("l{parent}")).children.insert(last, x_subtree);
        for alternative in alternatives(romaji) {
            for prefix in ['l', 'x'] {
                let target = tree.subtree(&format!("{prefix}{romaji}")).clone();
                let (parent, last) = split_last(&alternative);
                tree.subtree(&format!("{prefix}{parent}")).children.insert(last, target);
            }
        }
    }

    for (spelling, kana) in SPECIAL_CASES {
        tree.set(spelling, kana);
    }

    let doubled = CONSONANTS.iter().map(|(c, _)| *c).chain(["c", "y", "w", "j"]);
    for consonant in doubled {
        let c = consonant.chars().next().expect("single letter");
        let subtree = tree.children.get_mut(&c).expect("consonant subtree");
        let with_tsu = subtree.map_values(&|v| format!("っ{v}"));
        subtree.children.insert(c, with_tsu);
    }
    tree.children.get_mut(&'n').expect("n subtree").children.remove(&'n');
    tree
}

const BASIC_ROMAJI: &[(&str, &str)] = &[
    ("あ", "a"), ("い", "i"), ("う", "u"), ("え", "e"), ("お", "o"),
    ("か", "ka"), ("き", "ki"), ("く", "ku"), ("け", "ke"), ("こ", "ko"),
    ("さ", "sa"), ("し", "shi"), ("す", "su"), ("せ", "se"), ("そ", "so"),
    ("た", "ta"), ("ち", "chi"), ("つ", "tsu"), ("て", "te"), ("と", "to"),
    ("な", "na"), ("に", "ni"), ("ぬ", "nu"), ("ね", "ne"), ("の", "no"),
    ("は", "ha"), ("ひ", "hi"), ("ふ", "fu"), ("へ", "he"), ("ほ", "ho"),
    ("ま", "ma"), ("み", "mi"), ("む", "mu"), ("め", "me"), ("も", "mo"),
    ("ら", "ra"), ("り", "ri"), ("る", "ru"), ("れ", "re"), ("ろ", "ro"),
    ("や", "ya"), ("ゆ", "yu"), ("よ", "yo"),
    ("わ", "wa"), ("ゐ", "wi"), ("ゑ", "we"), ("を", "wo"),
    ("ん", "n"),
    ("が", "ga"), ("ぎ", "gi"), ("ぐ", "gu"), ("げ", "ge"), ("ご", "go"),
    ("ざ", "za"), ("じ", "ji"), ("ず", "zu"), ("ぜ", "ze"), ("ぞ", "zo"),
    ("だ", "da"), ("ぢ", "ji"), ("づ", "zu"), ("で", "de"), ("ど", "do"),
    ("ば", "ba"), ("び", "bi"), ("ぶ", "bu"), ("べ", "be"), ("ぼ", "bo"),
    ("ぱ", "pa"), ("ぴ", "pi"), ("ぷ", "pu"), ("ぺ", "pe"), ("ぽ", "po"),
    ("ゔぁ", "va"), ("ゔぃ", "vi"), ("ゔ", "vu"), ("ゔぇ", "ve"), ("ゔぉ", "vo"),
];

const KANA_SYMBOLS: [(&str, &str); 19] = [
    ("。", "."),
    ("、", ","),
    ("：", ":"),
    ("・", "/"),
    ("！", "!"),
    ("？", "?"),
    ("〜", "~"),
    ("ー", "-"),
    ("「", "‘"),
    ("」", "’"),
    ("『", "“"),
    ("』", "”"),
    ("［", "["),
    ("］", "]"),
    ("（", "("),
    ("）", ")"),
    ("｛", "{"),
    ("｝", "}"),
    ("　", " "),
];

const KANA_SMALL_Y: [(&str, &str); 3] = [("ゃ", "ya"), ("ゅ", "yu"), ("ょ", "yo")];
const KANA_SMALL_AIUEO: [(&str, &str); 5] = [("ぁ", "a"), ("ぃ", "i"), ("ぅ", "u"), ("ぇ", "e"), ("ぉ", "o")];
const YOON_KANA: [&str; 11] = ["き", "に", "ひ", "み", "り", "ぎ", "び", "ぴ", "ゔ", "く", "ふ"];
const YOON_EXCEPTIONS: [(&str, &str); 4] = [("し", "sh"), ("ち", "ch"), ("じ", "j"), ("ぢ", "j")];
const AMBIGUOUS_VOWELS: [&str; 8] = ["あ", "い", "う", "え", "お", "や", "ゆ", "よ"];

/// っ doubles these consonants; c becomes t (っち is tchi), others are left single.
fn sokuon_consonant(c: char) -> Option<char> {
    match c {
        'c' => Some('t'),
        'b' | 'd' | 'f' | 'g' | 'h' | 'j' | 'k' | 'm' | 'p' | 'q' | 'r' | 's' | 't' | 'v' | 'w' | 'x' | 'z' => Some(c),
        _ => None,
    }
}

fn create_kana_to_hepburn_map() -> Node {
    let mut tree = Node::default();
    for (kana, romaji) in BASIC_ROMAJI.iter().chain(&KANA_SYMBOLS) {
        tree.set(kana, *romaji);
    }
    for (kana, romaji) in KANA_SMALL_Y.iter().chain(&KANA_SMALL_AIUEO) {
        tree.set(kana, *romaji);
    }
    for kana in YOON_KANA {
        let first = tree.value_of(kana).chars().next().expect("romaji");
        for (small, romaji) in KANA_SMALL_Y {
            tree.set(&format!("{kana}{small}"), format!("{first}{romaji}"));
        }
    }
    for (kana, romaji) in YOON_EXCEPTIONS {
        for (small, small_romaji) in KANA_SMALL_Y {
            tree.set(&format!("{kana}{small}"), format!("{romaji}{}", &small_romaji[1..]));
        }
        tree.set(&format!("{kana}ぃ"), format!("{romaji}yi"));
        tree.set(&format!("{kana}ぇ"), format!("{romaji}e"));
    }

    let mut tsu = tree.map_values(&|v| match v.chars().next().and_then(sokuon_consonant) {
        Some(consonant) => format!("{consonant}{v}"),
        None => v.to_string(),
    });
    tsu.value = None;
    tree.children.insert('っ', tsu);

    for kana in AMBIGUOUS_VOWELS {
        let romaji = format!("n'{}", tree.value_of(kana));
        tree.set(&format!("ん{kana}"), romaji);
    }
    tree
}

static ROMAJI_TO_KANA: Lazy<Node> = Lazy::new(create_romaji_to_kana_map);
static KANA_TO_HEPBURN: Lazy<Node> = Lazy::new(create_kana_to_hepburn_map);

/// WanaKanaNet's `ApplyTrie` with `convertEnding`: the longest spellings first. A chunk without a
/// conversion keeps its input, except a final chunk ending on an unconverted node, which is handed to
/// `unconverted_ending` (ToHiragana keeps it, ToRomaji drops it).
fn apply_mapping(input: &str, root: &Node, unconverted_ending: impl Fn(&str) -> String) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut output = String::new();
    let mut start = 0;
    while start < chars.len() {
        let Some(mut node) = root.children.get(&chars[start]) else {
            output.push(chars[start]);
            start += 1;
            continue;
        };
        let mut end = start + 1;
        while let Some(next) = chars.get(end).and_then(|c| node.children.get(c)) {
            node = next;
            end += 1;
        }
        let chunk: String = chars[start..end].iter().collect();
        match &node.value {
            Some(value) => output.push_str(value),
            None if end == chars.len() => output.push_str(&unconverted_ending(&chunk)),
            None => output.push_str(&chunk),
        }
        start = end;
    }
    output
}

fn kana_of_romaji(input: &str) -> String {
    apply_mapping(input, &ROMAJI_TO_KANA, str::to_string)
}

fn romaji_of_kana(input: &str) -> String {
    apply_mapping(input, &KANA_TO_HEPBURN, |_| String::new())
}

const LONG_DASH: char = 'ー';

fn is_hiragana(c: char) -> bool {
    c == LONG_DASH || ('\u{3041}'..='\u{3096}').contains(&c)
}

fn is_katakana(c: char) -> bool {
    ('\u{30A1}'..='\u{30FC}').contains(&c)
}

fn is_romaji(c: char) -> bool {
    matches!(c as u32, 0x0000..=0x007F | 0x0100..=0x0101 | 0x0112..=0x0113 | 0x012A..=0x012B | 0x014C..=0x014D | 0x016A..=0x016B)
}

fn long_vowel(romaji_vowel: char) -> Option<char> {
    match romaji_vowel {
        'a' => Some('あ'),
        'i' => Some('い'),
        'u' | 'o' => Some('う'),
        'e' => Some('え'),
        _ => None,
    }
}

/// An inner ー after katakana becomes the vowel it lengthens; ー after other characters stays.
/// WanaKanaNet throws when ー follows ン or ッ, which have no vowel; that ー is dropped here.
fn katakana_to_hiragana(input: &str, is_destination_romaji: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut output = String::new();
    let mut previous_kana: Option<char> = None;
    for (index, &c) in chars.iter().enumerate() {
        let passes_through = c == '・' || (c == LONG_DASH && index == 0) || c == 'ヵ' || c == 'ヶ';
        if passes_through {
            output.push(c);
            continue;
        }
        if let (Some(previous), LONG_DASH) = (previous_kana, c) {
            let romaji_vowel = romaji_of_kana(&previous.to_string()).chars().next_back();
            if is_destination_romaji && romaji_vowel == Some('o') && is_katakana(chars[index - 1]) {
                output.push('お');
            } else if let Some(vowel) = romaji_vowel.and_then(long_vowel) {
                output.push(vowel);
            }
            continue;
        }
        if c != LONG_DASH && is_katakana(c) {
            let hiragana = char::from_u32(c as u32 - 0x60).unwrap_or(c);
            previous_kana = Some(hiragana);
            output.push(hiragana);
            continue;
        }
        previous_kana = None;
        output.push(c);
    }
    output
}

pub fn to_hiragana(input: &str) -> String {
    let has_kana = input.chars().any(|c| is_hiragana(c) || is_katakana(c));
    let has_romaji = input.chars().any(is_romaji);
    if has_kana && has_romaji {
        return kana_of_romaji(&katakana_to_hiragana(input, false).to_lowercase());
    }
    if !input.is_empty() && input.chars().all(is_romaji) {
        return kana_of_romaji(&input.to_lowercase());
    }
    katakana_to_hiragana(input, false)
}

pub fn to_romaji(input: &str) -> String {
    romaji_of_kana(&katakana_to_hiragana(input, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_romaji_matches_wanakana_net() {
        let cases = [
            ("e す", "e su"),
            ("u ky", "u ky"),
            ("n ん", "n n"),
            ("ヴ_C4", "vu_C4"),
            ("o うぉ", "o uo"),
            ("ふぁ", "fua"),
            ("しぇ", "she"),
            ("じぃ", "jyi"),
            ("くゃ", "kya"),
            ("きぃ", "kii"),
            ("てゃ", "teya"),
            ("っち", "tchi"),
            ("っな", "na"),
            ("っa", "っa"),
            ("かっ", "ka"),
            ("っっ", "っ"),
            ("んあ", "n'a"),
            ("かー", "ka-"),
            ("コーヒー", "koohii"),
            ("ヲー", "woo"),
            ("ーカ", "-ka"),
            ("ア・イ", "a/i"),
            ("ヶ", "ヶ"),
            ("R", "R"),
        ];
        for (input, expected) in cases {
            assert_eq!(to_romaji(input), expected, "{input}");
        }
    }

    #[test]
    fn to_hiragana_matches_wanakana_net() {
        let cases = [
            ("カー", "かあ"),
            ("コーヒー", "こうひい"),
            ("ソーダka", "そうだか"),
            ("ヲー", "をう"),
            ("kaー", "かー"),
            ("ny", "ny"),
            ("nyx", "nyx"),
            ("nw", "んw"),
            ("kwi", "kwい"),
            ("suli", "すぃ"),
            ("rra", "っら"),
            ("ulo", "うぉ"),
            ("kye", "きぇ"),
        ];
        for (input, expected) in cases {
            assert_eq!(to_hiragana(input), expected, "{input}");
        }
    }
}
