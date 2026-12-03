//! G2P and the built-in phonemizers.

pub mod base;
pub mod builtin;
mod data;
pub mod g2p;
pub mod pinyin;
pub mod util;
pub mod wanakana;
mod yaml_util;

#[cfg(test)]
mod test_support;

pub use builtin::register_builtin_phonemizers;
