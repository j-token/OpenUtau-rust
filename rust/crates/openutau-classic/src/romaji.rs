//! Kana to Hepburn romaji for oto search terms, covering what `WanaKana.ToRomaji` produces for
//! aliases: hiragana and katakana, contracted sounds, ん, っ and ー. Other characters pass through.

fn base_romaji(c: char) -> Option<&'static str> {
    Some(match c {
        'あ' => "a", 'い' => "i", 'う' => "u", 'え' => "e", 'お' => "o",
        'か' => "ka", 'き' => "ki", 'く' => "ku", 'け' => "ke", 'こ' => "ko",
        'さ' => "sa", 'し' => "shi", 'す' => "su", 'せ' => "se", 'そ' => "so",
        'た' => "ta", 'ち' => "chi", 'つ' => "tsu", 'て' => "te", 'と' => "to",
        'な' => "na", 'に' => "ni", 'ぬ' => "nu", 'ね' => "ne", 'の' => "no",
        'は' => "ha", 'ひ' => "hi", 'ふ' => "fu", 'へ' => "he", 'ほ' => "ho",
        'ま' => "ma", 'み' => "mi", 'む' => "mu", 'め' => "me", 'も' => "mo",
        'や' => "ya", 'ゆ' => "yu", 'よ' => "yo",
        'ら' => "ra", 'り' => "ri", 'る' => "ru", 'れ' => "re", 'ろ' => "ro",
        'わ' => "wa", 'ゐ' => "wi", 'ゑ' => "we", 'を' => "wo", 'ん' => "n",
        'が' => "ga", 'ぎ' => "gi", 'ぐ' => "gu", 'げ' => "ge", 'ご' => "go",
        'ざ' => "za", 'じ' => "ji", 'ず' => "zu", 'ぜ' => "ze", 'ぞ' => "zo",
        'だ' => "da", 'ぢ' => "ji", 'づ' => "zu", 'で' => "de", 'ど' => "do",
        'ば' => "ba", 'び' => "bi", 'ぶ' => "bu", 'べ' => "be", 'ぼ' => "bo",
        'ぱ' => "pa", 'ぴ' => "pi", 'ぷ' => "pu", 'ぺ' => "pe", 'ぽ' => "po",
        'ゔ' => "vu",
        'ぁ' => "a", 'ぃ' => "i", 'ぅ' => "u", 'ぇ' => "e", 'ぉ' => "o",
        'ゃ' => "ya", 'ゅ' => "yu", 'ょ' => "yo", 'ゎ' => "wa", 'ゕ' => "ka", 'ゖ' => "ke",
        'ー' => "-",
        _ => return None,
    })
}

fn special_pair(first: char, second: char) -> Option<&'static str> {
    Some(match (first, second) {
        ('て', 'ぃ') => "ti", ('で', 'ぃ') => "di", ('と', 'ぅ') => "tu", ('ど', 'ぅ') => "du",
        ('う', 'ぃ') => "wi", ('う', 'ぇ') => "we", ('う', 'ぉ') => "wo",
        ('ふ', 'ぁ') => "fa", ('ふ', 'ぃ') => "fi", ('ふ', 'ぇ') => "fe", ('ふ', 'ぉ') => "fo",
        ('し', 'ぇ') => "she", ('ち', 'ぇ') => "che", ('じ', 'ぇ') => "je",
        ('つ', 'ぁ') => "tsa", ('つ', 'ぃ') => "tsi", ('つ', 'ぇ') => "tse", ('つ', 'ぉ') => "tso",
        ('ゔ', 'ぁ') => "va", ('ゔ', 'ぃ') => "vi", ('ゔ', 'ぇ') => "ve", ('ゔ', 'ぉ') => "vo",
        ('い', 'ぇ') => "ye",
        _ => return None,
    })
}

fn to_hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

/// Romaji of a kana followed by a small ゃ/ゅ/ょ/ぇ, e.g. きゃ -> kya, しゃ -> sha.
fn contracted(first: &str, small: char) -> Option<String> {
    let vowel = match small {
        'ゃ' => "a",
        'ゅ' => "u",
        'ょ' => "o",
        'ぇ' => "e",
        _ => return None,
    };
    let stem = first.strip_suffix('i')?;
    if stem.is_empty() {
        return None;
    }
    Some(if matches!(stem, "sh" | "ch" | "j") { format!("{stem}{vowel}") } else { format!("{stem}y{vowel}") })
}

pub fn to_romaji(input: &str) -> String {
    let chars: Vec<char> = input.chars().map(to_hiragana).collect();
    let mut pieces: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if let Some(pair) = next.and_then(|n| special_pair(c, n)) {
            pieces.push(pair.into());
            i += 2;
            continue;
        }
        if let Some(base) = base_romaji(c) {
            if let Some(joined) = next.and_then(|n| contracted(base, n)) {
                pieces.push(joined);
                i += 2;
                continue;
            }
            pieces.push(base.into());
        } else {
            pieces.push(c.to_string());
        }
        i += 1;
    }
    let mut out = String::new();
    for idx in 0..pieces.len() {
        let piece = &pieces[idx];
        let following = pieces.get(idx + 1);
        match piece.as_str() {
            "っ" => match following.and_then(|f| f.chars().next()).filter(|c| c.is_ascii_alphabetic() && !"aeiou".contains(*c)) {
                Some(consonant) => out.push(consonant),
                None => out.push_str("tsu"),
            },
            "n" if following.is_some_and(|f| f.starts_with(['a', 'i', 'u', 'e', 'o', 'y'])) => out.push_str("n'"),
            _ => out.push_str(piece),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kana_becomes_hepburn() {
        assert_eq!(to_romaji("きゃ"), "kya");
        assert_eq!(to_romaji("しゅ"), "shu");
        assert_eq!(to_romaji("カ"), "ka");
        assert_eq!(to_romaji("がっこう"), "gakkou");
        assert_eq!(to_romaji("きんえん"), "kin'en");
        assert_eq!(to_romaji("ふぁ"), "fa");
        assert_eq!(to_romaji("a か"), "a ka");
    }
}
