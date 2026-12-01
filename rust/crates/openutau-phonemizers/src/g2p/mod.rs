//! Grapheme-to-phoneme conversion (`OpenUtau.Api.IG2p` and `OpenUtau.Core.G2p`).

mod dictionary;
mod fallbacks;
mod languages;
mod pack;
mod remapper;
pub mod zip_util;

pub use dictionary::{G2pDictionary, G2pDictionaryBuilder, G2pDictionaryData, G2pEntry, G2pSymbolData};
pub use fallbacks::G2pFallbacks;
pub use languages::*;
pub use pack::{remove_tail_digits, G2pPack, G2pPackConfig};
pub use remapper::G2pRemapper;

use std::sync::Arc;

/// `IG2p`. Implementations are shared between phonemizer instances, so queries take `&self`.
pub trait G2p: Send + Sync {
    fn is_valid_symbol(&self, symbol: &str) -> bool;
    fn is_vowel(&self, symbol: &str) -> bool;
    /// True for semivowels and liquids, like y, w, l, r in English.
    fn is_glide(&self, symbol: &str) -> bool;
    /// Phonemes of a grapheme, `None` when unknown.
    fn query(&self, grapheme: &str) -> Option<Vec<String>>;
    /// Phonemes of a hint, without invalid symbols. C# callers default `separator` to `' '`.
    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>>;
}

pub type G2pRef = Arc<dyn G2p>;

/// `IG2pSymbols`: exposes a phonemizer's symbol lookup to other plugins.
pub trait G2pSymbols {
    fn get_symbols(&self, note: &openutau_core::api::Note) -> Option<Vec<String>>;
}
