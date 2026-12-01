use std::collections::{HashMap, HashSet};

use super::G2p;
use crate::yaml_util;

/// `G2pDictionaryData.SymbolData`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct G2pSymbolData {
    pub symbol: String,
    pub r#type: String,
}

/// `G2pDictionaryData.Entry`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct G2pEntry {
    pub grapheme: String,
    pub phonemes: Vec<String>,
}

/// `G2pDictionaryData`, the YAML dictionary format (`symbols` and `entries`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct G2pDictionaryData {
    pub symbols: Vec<G2pSymbolData>,
    pub entries: Vec<G2pEntry>,
}

impl G2pDictionaryData {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let doc = yaml_util::parse(text)?;
        Ok(Self::from_value(&doc))
    }

    pub fn from_value(doc: &serde_yaml::Value) -> Self {
        let symbols = yaml_util::get_seq(doc, "symbols")
            .iter()
            .map(|s| G2pSymbolData {
                symbol: yaml_util::get_str(s, "symbol").unwrap_or_default(),
                r#type: yaml_util::get_str(s, "type").unwrap_or_default(),
            })
            .collect();
        let entries = yaml_util::get_seq(doc, "entries")
            .iter()
            .map(|e| G2pEntry {
                grapheme: yaml_util::get_str(e, "grapheme").unwrap_or_default(),
                phonemes: yaml_util::get(e, "phonemes").map(yaml_util::string_list).unwrap_or_default(),
            })
            .collect();
        G2pDictionaryData { symbols, entries }
    }
}

#[derive(Clone, Copy)]
struct SymbolInfo {
    id: u32,
    is_vowel: bool,
}

/// `G2pDictionary`. The C# trie is replaced by a hash map of whole graphemes: lookups are exact-match
/// either way, and entries store interned symbol ids to stay compact.
pub struct G2pDictionary {
    entries: HashMap<Box<str>, Box<[u32]>>,
    symbol_names: Vec<Box<str>>,
    symbols: HashMap<Box<str>, SymbolInfo>,
    glides: HashSet<Box<str>>,
}

impl G2pDictionary {
    pub fn builder() -> G2pDictionaryBuilder {
        G2pDictionaryBuilder::default()
    }

    fn resolve(&self, ids: &[u32]) -> Vec<String> {
        ids.iter().map(|&id| self.symbol_names[id as usize].to_string()).collect()
    }
}

impl G2p for G2pDictionary {
    fn is_valid_symbol(&self, symbol: &str) -> bool {
        self.symbols.contains_key(symbol)
    }

    fn is_vowel(&self, symbol: &str) -> bool {
        self.symbols.get(symbol).is_some_and(|s| s.is_vowel)
    }

    fn is_glide(&self, symbol: &str) -> bool {
        self.glides.contains(symbol)
    }

    fn query(&self, grapheme: &str) -> Option<Vec<String>> {
        self.entries.get(grapheme).map(|ids| self.resolve(ids))
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        Some(hint.split(separator).filter(|s| self.symbols.contains_key(*s)).map(String::from).collect())
    }
}

/// `G2pDictionary.Builder`. Symbols must be added before the entries that use them,
/// because entries keep only symbols known at the time they are added.
#[derive(Default)]
pub struct G2pDictionaryBuilder {
    entries: HashMap<Box<str>, Box<[u32]>>,
    symbol_names: Vec<Box<str>>,
    symbols: HashMap<Box<str>, SymbolInfo>,
    glides: HashSet<Box<str>>,
}

impl G2pDictionaryBuilder {
    fn set_vowel(&mut self, symbol: &str, is_vowel: bool) {
        if let Some(info) = self.symbols.get_mut(symbol) {
            info.is_vowel = is_vowel;
            return;
        }
        let id = self.symbol_names.len() as u32;
        self.symbol_names.push(symbol.into());
        self.symbols.insert(symbol.into(), SymbolInfo { id, is_vowel });
    }

    /// `AddSymbol(string symbol, string type)`: `vowel` is a vowel, `semivowel` and `liquid` are glides.
    pub fn add_symbol_type(&mut self, symbol: &str, symbol_type: &str) -> &mut Self {
        self.set_vowel(symbol, symbol_type == "vowel");
        if symbol_type == "semivowel" || symbol_type == "liquid" {
            self.glides.insert(symbol.into());
        } else {
            self.glides.remove(symbol);
        }
        self
    }

    pub fn add_symbol(&mut self, symbol: &str, is_vowel: bool) -> &mut Self {
        self.set_vowel(symbol, is_vowel);
        self
    }

    pub fn add_symbol_glide(&mut self, symbol: &str, is_vowel: bool, is_glide: bool) -> &mut Self {
        self.set_vowel(symbol, is_vowel);
        if is_glide && !is_vowel {
            self.glides.insert(symbol.into());
        } else {
            self.glides.remove(symbol);
        }
        self
    }

    pub fn add_entry<S: AsRef<str>>(&mut self, grapheme: &str, symbols: impl IntoIterator<Item = S>) -> &mut Self {
        let ids: Box<[u32]> =
            symbols.into_iter().filter_map(|s| self.symbols.get(s.as_ref()).map(|info| info.id)).collect();
        self.entries.insert(grapheme.into(), ids);
        self
    }

    pub fn load(&mut self, text: &str) -> anyhow::Result<&mut Self> {
        let data = G2pDictionaryData::parse(text)?;
        Ok(self.load_data(&data))
    }

    pub fn load_data(&mut self, data: &G2pDictionaryData) -> &mut Self {
        for symbol in &data.symbols {
            self.add_symbol_type(&symbol.symbol, &symbol.r#type);
        }
        for entry in &data.entries {
            self.add_entry(&entry.grapheme, &entry.phonemes);
        }
        self
    }

    pub fn build(&mut self) -> G2pDictionary {
        let taken = std::mem::take(self);
        G2pDictionary {
            entries: taken.entries,
            symbol_names: taken.symbol_names,
            symbols: taken.symbols,
            glides: taken.glides,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_keep_only_symbols_known_when_added() {
        let mut builder = G2pDictionary::builder();
        builder.add_symbol_type("a", "vowel").add_symbol_type("l", "liquid");
        builder.add_entry("al", ["a", "l", "x"]);
        builder.add_symbol("x", false);
        let dict = builder.build();

        assert_eq!(dict.query("al"), Some(vec!["a".to_string(), "l".to_string()]));
        assert!(dict.is_vowel("a"));
        assert!(dict.is_glide("l"));
        assert_eq!(dict.query("a"), None);
    }

    #[test]
    fn yaml_scalars_of_any_type_are_strings() {
        let mut builder = G2pDictionary::builder();
        builder
            .load("symbols:\n- {symbol: '1', type: vowel}\nentries:\n- {grapheme: one, phonemes: [1]}\n")
            .unwrap();
        assert_eq!(builder.build().query("one"), Some(vec!["1".to_string()]));
    }
}
