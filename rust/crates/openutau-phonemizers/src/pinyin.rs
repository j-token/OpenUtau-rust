//! Port of the csharp-pinyin 1.0.0 library (`Pinyin.Pinyin`, `Pinyin.Jyutping`) that OpenUtau uses to
//! romanize hanzi lyrics, limited to the `NORMAL` (toneless) style every OpenUtau caller asks for.
//!
//! The tables in `data/pinyin` are the library's embedded dictionaries as its `DictUtil` loads them
//! (later duplicates win, `user_dict.txt` merged into the phrases after its tone numbers are turned
//! into tone marks), with every reading converted by the library's own `NORMAL` converter. Mandarin
//! drops tone marks and writes ü as v; Cantonese drops the trailing tone digit. Only the first reading
//! of a character is kept, the only one `HanziToPinyin` and `GetDefaultPinyin(...)[0]` return, and
//! `phrases_map.txt` keeps only its keys, the only part `IsPolyphonic` reads. Each table is sorted by
//! the UTF-8 bytes of its keys so it can be searched in place.

use once_cell::sync::Lazy;

/// `key:value` lines sorted by key, searched without building owned maps.
struct SortedTable {
    text: &'static str,
    line_starts: Vec<u32>,
}

impl SortedTable {
    fn new(text: &'static str) -> SortedTable {
        let mut line_starts = Vec::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            if line.trim_end_matches(['\r', '\n']).is_empty() {
                start += line.len();
                continue;
            }
            line_starts.push(start as u32);
            start += line.len();
        }
        SortedTable { text, line_starts }
    }

    fn line(&self, index: usize) -> (&'static str, &'static str) {
        let rest = &self.text[self.line_starts[index] as usize..];
        // A Windows checkout with core.autocrlf embeds the data files with CRLF line ends.
        let line = rest.split('\n').next().unwrap_or("").trim_end_matches('\r');
        line.split_once(':').unwrap_or((line, ""))
    }

    fn get(&self, key: &str) -> Option<&'static str> {
        let index = self.line_starts.binary_search_by(|&start| {
            let rest = &self.text[start as usize..];
            let line_key = rest.split(['\r', '\n', ':']).next().unwrap_or("");
            line_key.as_bytes().cmp(key.as_bytes())
        });
        index.ok().map(|i| self.line(i).1)
    }

    fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}

/// `ChineseG2p`: one language's dictionaries.
pub struct ChineseG2p {
    polyphonic: SortedTable,
    trad_to_sim: SortedTable,
    words: SortedTable,
    phrases: SortedTable,
}

macro_rules! dictionary {
    ($language:literal) => {
        ChineseG2p {
            polyphonic: SortedTable::new(include_str!(concat!("../data/pinyin/", $language, "/polyphonic.txt"))),
            trad_to_sim: SortedTable::new(include_str!(concat!("../data/pinyin/", $language, "/trans_word.txt"))),
            words: SortedTable::new(include_str!(concat!("../data/pinyin/", $language, "/word.txt"))),
            phrases: SortedTable::new(include_str!(concat!("../data/pinyin/", $language, "/phrases.txt"))),
        }
    };
}

/// `Pinyin.Pinyin.Instance`: Mandarin pinyin.
pub static PINYIN: Lazy<ChineseG2p> = Lazy::new(|| dictionary!("mandarin"));

/// `Pinyin.Jyutping.Instance`: Cantonese jyutping.
pub static JYUTPING: Lazy<ChineseG2p> = Lazy::new(|| dictionary!("cantonese"));

impl ChineseG2p {
    pub fn trad_to_sim<'a>(&self, text: &'a str) -> &'a str {
        self.trad_to_sim.get(text).unwrap_or(text)
    }

    pub fn is_hanzi(&self, text: &str) -> bool {
        self.words.contains(self.trad_to_sim(text))
    }

    pub fn is_polyphonic(&self, text: &str) -> bool {
        self.polyphonic.contains(text)
    }

    /// `GetDefaultPinyin(hanzi, NORMAL)[0]`: the text itself when it is not in the dictionary.
    pub fn default_pinyin(&self, hanzi: &str) -> String {
        self.words.get(hanzi).unwrap_or(hanzi).to_string()
    }

    fn phrase_readings(&self, hanzi: &[&str]) -> Option<std::str::Split<'static, char>> {
        self.phrases.get(&hanzi.concat()).map(|readings| readings.split(','))
    }

    /// `HanziToPinyin(input, NORMAL, Error.Default).ToStrList()`, which equals the `pinyin` of each
    /// result: input items that are not hanzi come back unchanged.
    ///
    /// Characters are converted one by one, except that a polyphonic character takes its reading
    /// from the longest dictionary phrase (4 down to 2 characters) that starts at it, starts one
    /// character before it, ends at it or ends one character after it; a phrase reaching back
    /// replaces the readings already produced for its earlier characters.
    pub fn hanzi_to_pinyin<S: AsRef<str>>(&self, input: &[S]) -> Vec<String> {
        let mut positions = Vec::new();
        let mut hanzi: Vec<&str> = Vec::new();
        for (i, item) in input.iter().enumerate() {
            let item = item.as_ref();
            if item.is_empty() {
                continue;
            }
            let simplified = self.trad_to_sim(item);
            if self.words.contains(simplified) {
                hanzi.push(simplified);
                positions.push(i);
            }
        }

        let readings = self.convert(&hanzi);

        let mut readings = readings.into_iter();
        let mut positions = positions.into_iter().peekable();
        input
            .iter()
            .enumerate()
            .map(|(i, item)| match positions.next_if_eq(&i) {
                Some(_) => readings.next().unwrap_or_default(),
                None => item.as_ref().to_string(),
            })
            .collect()
    }

    fn convert(&self, hanzi: &[&str]) -> Vec<String> {
        let count = hanzi.len();
        let mut readings: Vec<String> = Vec::with_capacity(count);
        let mut cursor = 0;
        while cursor < count {
            let current = hanzi[cursor];
            // `hanzi` holds simplified characters, but C# runs them through `IsHanzi` again,
            // which maps them a second time.
            if !self.is_hanzi(current) {
                readings.push(current.to_string());
                cursor += 1;
                continue;
            }
            if !self.is_polyphonic(current) {
                readings.push(self.default_pinyin(current));
                cursor += 1;
                continue;
            }

            let mut found = false;
            let mut length = 4;
            while length >= 2 && !found {
                if cursor + length <= count {
                    if let Some(phrase) = self.phrase_readings(&hanzi[cursor..cursor + length]) {
                        readings.extend(phrase.map(String::from));
                        cursor += length;
                        found = true;
                    }
                }
                // C# checks `cursor + length` here although the window starts at `cursor - 1`.
                if cursor >= 1 && cursor + length <= count && !found {
                    if let Some(phrase) = self.phrase_readings(&hanzi[cursor - 1..cursor - 1 + length]) {
                        readings.pop();
                        readings.extend(phrase.map(String::from));
                        cursor += length - 1;
                        found = true;
                    }
                }
                if cursor + 1 >= length && cursor < count && !found {
                    if let Some(phrase) = self.phrase_readings(&hanzi[cursor + 1 - length..cursor + 1]) {
                        readings.truncate(readings.len() - (length - 1));
                        readings.extend(phrase.map(String::from));
                        cursor += 1;
                        found = true;
                    }
                }
                if cursor + 2 >= length && cursor + 2 <= count && !found {
                    if let Some(phrase) = self.phrase_readings(&hanzi[cursor + 2 - length..cursor + 2]) {
                        readings.truncate(readings.len() - (length - 2));
                        readings.extend(phrase.map(String::from));
                        cursor += 2;
                        found = true;
                    }
                }
                length -= 1;
            }
            if !found {
                readings.push(self.default_pinyin(current));
                cursor += 1;
            }
        }
        readings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_sorted(table: &SortedTable) {
        let keys: Vec<&str> = (0..table.line_starts.len()).map(|i| table.line(i).0).collect();
        assert!(keys.windows(2).all(|w| w[0].as_bytes() < w[1].as_bytes()));
    }

    #[test]
    fn dictionary_tables_are_strictly_sorted_by_key() {
        for g2p in [&*PINYIN, &*JYUTPING] {
            for table in [&g2p.polyphonic, &g2p.trad_to_sim, &g2p.words, &g2p.phrases] {
                assert!(!table.line_starts.is_empty());
                assert_sorted(table);
            }
        }
    }

    #[test]
    fn mandarin_uses_phrases_for_polyphonic_characters() {
        let lyrics = ["中", "国", "银", "行", "a", "行", "长"];

        assert_eq!(PINYIN.hanzi_to_pinyin(&lyrics), ["zhong", "guo", "yin", "hang", "a", "hang", "zhang"]);
    }

    #[test]
    fn mandarin_converts_traditional_characters_and_keeps_other_text() {
        assert_eq!(PINYIN.hanzi_to_pinyin(&["國", "", "ni", "中国", "女"]), ["guo", "", "ni", "中国", "nv"]);
    }

    #[test]
    fn cantonese_drops_tone_digits() {
        assert_eq!(JYUTPING.hanzi_to_pinyin(&["香", "港", "你", "好"]), ["hoeng", "gong", "nei", "hou"]);
    }

    #[test]
    fn default_pinyin_returns_unknown_text_unchanged() {
        assert_eq!(PINYIN.default_pinyin("鸡"), "ji");
        assert_eq!(PINYIN.default_pinyin("ni"), "ni");
    }
}
