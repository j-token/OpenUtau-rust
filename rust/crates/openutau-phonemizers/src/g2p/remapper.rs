use std::collections::{HashMap, HashSet};

use super::{G2p, G2pRef};

/// `G2pRemapper`: renames the phonemes of another G2P and declares its own symbol set.
pub struct G2pRemapper {
    mapped: G2pRef,
    /// Symbol to is-vowel.
    phoneme_symbols: HashMap<String, bool>,
    replacements: HashMap<String, String>,
    glide_symbols: HashSet<String>,
}

impl G2pRemapper {
    pub fn new(
        mapped: G2pRef,
        phoneme_symbols: HashMap<String, bool>,
        replacements: HashMap<String, String>,
        glide_symbols: Option<HashSet<String>>,
    ) -> Self {
        G2pRemapper { mapped, phoneme_symbols, replacements, glide_symbols: glide_symbols.unwrap_or_default() }
    }
}

impl G2p for G2pRemapper {
    fn is_valid_symbol(&self, symbol: &str) -> bool {
        self.phoneme_symbols.contains_key(symbol)
    }

    fn is_vowel(&self, symbol: &str) -> bool {
        self.phoneme_symbols.get(symbol).copied().unwrap_or(false)
    }

    fn is_glide(&self, symbol: &str) -> bool {
        self.glide_symbols.contains(symbol)
    }

    fn query(&self, grapheme: &str) -> Option<Vec<String>> {
        let mut phonemes = self.mapped.query(grapheme)?;
        for phoneme in &mut phonemes {
            if let Some(replacement) = self.replacements.get(phoneme.as_str()) {
                *phoneme = replacement.clone();
            }
        }
        Some(phonemes)
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        Some(hint.split(separator).filter(|s| self.phoneme_symbols.contains_key(*s)).map(String::from).collect())
    }
}
