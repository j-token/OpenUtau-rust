//! Port of `Util/SplitLyrics.cs`: splits pasted lyric text into note lyrics and joins them back.

use openutau_core::api::to_unicode_elements;

fn is_whitespace(text: &str) -> bool {
    text.chars().any(char::is_whitespace)
}

/// CJK Unified Ideographs, Hiragana, Katakana or Hangul Syllables: one lyric per character.
fn is_standalone(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{AC00}'..='\u{D7AF}')
    })
}

/// Small kana that join the preceding kana.
fn is_contracted(text: &str) -> bool {
    text.chars().any(|c| "ゃゅょぁぃぅぇぉャュョァィゥェォ".contains(c))
}

pub fn split(text: Option<&str>) -> Vec<String> {
    let Some(text) = text else {
        return Vec::new();
    };
    let mut lyrics = Vec::new();
    let mut builder = String::new();
    let mut elements = to_unicode_elements(text).into_iter();
    while let Some(ele) = elements.next() {
        if is_whitespace(&ele) {
            if !builder.is_empty() {
                lyrics.push(std::mem::take(&mut builder));
            }
        } else if is_contracted(&ele) {
            builder.push_str(&ele);
            lyrics.push(std::mem::take(&mut builder));
        } else if is_standalone(&ele) {
            if !builder.is_empty() {
                lyrics.push(std::mem::take(&mut builder));
            }
            builder.push_str(&ele);
        } else if ele == "\"" {
            for quoted in elements.by_ref() {
                if quoted == "\"" {
                    lyrics.push(std::mem::take(&mut builder));
                    break;
                }
                builder.push_str(&quoted);
            }
        } else {
            if !builder.is_empty() && is_standalone(&builder) {
                lyrics.push(std::mem::take(&mut builder));
            }
            builder.push_str(&ele);
        }
    }
    if !builder.is_empty() {
        lyrics.push(builder);
    }
    lyrics
}

pub fn join<S: AsRef<str>>(lyrics: impl IntoIterator<Item = S>) -> String {
    let mut builder = String::new();
    for lyric in lyrics {
        let lyric = lyric.as_ref();
        if !builder.is_empty() {
            builder.push(' ');
        }
        let units: Vec<u16> = lyric.encode_utf16().collect();
        let second_is_contracted = units.len() == 2 && is_contracted(&String::from_utf16_lossy(&units[1..]));
        if units.is_empty() {
            builder.push_str("\"\"");
        } else if is_whitespace(lyric) {
            builder.push_str(&format!("\"{lyric}\""));
        } else if is_standalone(lyric) && units.len() != 1 && !second_is_contracted {
            builder.push_str(&format!("\"{lyric}\""));
        } else {
            builder.push_str(lyric);
        }
    }
    builder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_separates_words_and_single_characters() {
        let result = split(Some("a word中文русский가각갂ひらがな \"がな\" \"\" \"two words\""));

        assert_eq!(
            result,
            ["a", "word", "中", "文", "русский", "가", "각", "갂", "ひ", "ら", "が", "な", "がな", "", "two words"]
        );
    }

    #[test]
    fn join_quotes_multi_character_and_spaced_lyrics() {
        let lyrics = ["a", "word", "中", "文", "русский", "가", "각", "갂", "ひ", "ら", "が", "な", "がな", "", "two words"];

        assert_eq!(join(lyrics), "a word 中 文 русский 가 각 갂 ひ ら が な \"がな\" \"\" \"two words\"");
    }

    #[test]
    fn split_reverses_join() {
        let lyrics = [
            "a", "word", "中", "文", "中文", " ", "    ", "-", "12 3# $%^", "中русский", "русский", "ひ", "ら", "が", "な", "がな",
            "two words", "가", "각", "갂", "갃간",
        ];

        assert_eq!(split(Some(&join(lyrics))), lyrics);
    }

    #[test]
    fn split_of_none_is_empty() {
        assert!(split(None).is_empty());
    }
}
