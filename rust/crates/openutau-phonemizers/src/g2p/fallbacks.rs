use super::{G2p, G2pRef};

/// `G2pFallbacks`: queries each dictionary in order and returns the first answer.
pub struct G2pFallbacks {
    dictionaries: Vec<G2pRef>,
}

impl G2pFallbacks {
    pub fn new(dictionaries: Vec<G2pRef>) -> Self {
        G2pFallbacks { dictionaries }
    }
}

impl G2p for G2pFallbacks {
    fn is_valid_symbol(&self, symbol: &str) -> bool {
        self.dictionaries.iter().any(|d| d.is_valid_symbol(symbol))
    }

    fn is_vowel(&self, symbol: &str) -> bool {
        self.dictionaries.iter().find(|d| d.is_valid_symbol(symbol)).is_some_and(|d| d.is_vowel(symbol))
    }

    fn is_glide(&self, symbol: &str) -> bool {
        self.dictionaries.iter().find(|d| d.is_valid_symbol(symbol)).is_some_and(|d| d.is_glide(symbol))
    }

    fn query(&self, grapheme: &str) -> Option<Vec<String>> {
        self.dictionaries.iter().find_map(|d| d.query(grapheme))
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        self.dictionaries.iter().find_map(|d| d.unpack_hint(hint, separator))
    }
}
