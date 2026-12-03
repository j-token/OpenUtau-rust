use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_ml::onnx::OnnxRunnerChoice;
use ort::session::Session;
use ort::value::Tensor;
use parking_lot::Mutex;
use regex::Regex;

use super::{zip_util, G2p, G2pDictionary, G2pDictionaryBuilder};
use crate::util::{read_lines, split_whitespace_keep_empty, to_lower_invariant};

static ALL_PUNCT: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\p{P}$").unwrap());

const START_TOKEN: i32 = 2;
const MAX_TARGET_LENGTH: usize = 48;

/// `G2pPack.RemoveTailDigits`, e.g. stress marks in `AH0`.
pub fn remove_tail_digits(s: &str) -> String {
    s.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
}

/// How a language pack is read and how its neural model sees words.
pub struct G2pPackConfig {
    /// Model grapheme vocabulary; the first four entries are reserved tokens.
    pub graphemes: &'static [&'static str],
    /// Model phoneme vocabulary; the first four entries are reserved tokens.
    pub phonemes: &'static [&'static str],
    /// Dictionary files inside the zip, read in order into one dictionary.
    pub dict_files: &'static [&'static str],
    /// Whether the zip holds `g2p.onnx` (the Japanese mono pack has no model).
    pub has_model: bool,
    pub prep_grapheme: fn(&str) -> String,
    pub prep_phoneme: fn(&str) -> String,
    /// Rewrites a word before it is encoded for prediction (the Korean pack splits syllables into jamo).
    pub prep_predict: fn(&str) -> String,
}

pub fn identity(s: &str) -> String {
    s.to_string()
}

pub fn lower(s: &str) -> String {
    to_lower_invariant(s)
}

pub fn lower_without_tail_digits(s: &str) -> String {
    remove_tail_digits(&to_lower_invariant(s))
}

/// `G2pPack`: a dictionary backed by a transformer model that predicts unknown words.
pub struct G2pPack {
    grapheme_indexes: HashMap<char, i32>,
    phonemes: &'static [&'static str],
    dict: G2pDictionary,
    session: Option<Mutex<Session>>,
    pred_cache: Mutex<HashMap<String, Vec<String>>>,
    prep_predict: fn(&str) -> String,
}

impl G2pPack {
    pub fn load(data: &[u8], config: &G2pPackConfig) -> anyhow::Result<G2pPack> {
        let mut builder = G2pDictionary::builder();
        let phones = zip_util::extract_text(data, "phones.txt")?.unwrap_or_default();
        for line in read_lines(&phones) {
            let parts = split_whitespace_keep_empty(line.trim());
            if parts.len() == 2 {
                builder.add_symbol_type(&(config.prep_phoneme)(parts[0]), parts[1]);
            }
        }
        for file in config.dict_files {
            let text = zip_util::extract_text(data, file)?.unwrap_or_default();
            add_dict_lines(&mut builder, &text, config);
        }
        let session = if config.has_model {
            let model = zip_util::extract_bytes(data, "g2p.onnx")?
                .ok_or_else(|| anyhow::anyhow!("g2p.onnx not found in G2P pack"))?;
            match openutau_ml::onnx::session_from_memory(&model, OnnxRunnerChoice::Cpu) {
                Ok(session) => Some(Mutex::new(session)),
                Err(e) => {
                    log::error!("Failed to create G2P inference session: {e:#}");
                    None
                }
            }
        } else {
            None
        };
        let grapheme_indexes = config
            .graphemes
            .iter()
            .enumerate()
            .skip(4)
            .filter_map(|(i, g)| {
                let mut chars = g.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Some((c, i as i32)),
                    _ => None,
                }
            })
            .collect();
        Ok(G2pPack {
            grapheme_indexes,
            phonemes: config.phonemes,
            dict: builder.build(),
            session,
            pred_cache: Mutex::new(HashMap::new()),
            prep_predict: config.prep_predict,
        })
    }

    fn encode_word(&self, grapheme: &str) -> Vec<i32> {
        to_lower_invariant(grapheme).chars().filter_map(|c| self.grapheme_indexes.get(&c).copied()).collect()
    }

    fn predict(&self, grapheme: &str) -> Vec<String> {
        let word = (self.prep_predict)(grapheme);
        let src = self.encode_word(&word);
        let Some(session) = &self.session else {
            return Vec::new();
        };
        if src.is_empty() {
            return Vec::new();
        }
        match run_model(&mut session.lock(), &src) {
            Ok(indexes) => indexes.iter().map(|&i| self.phonemes.get(i as usize).copied().unwrap_or("").to_string()).collect(),
            Err(e) => {
                log::error!("G2P prediction failed for {grapheme}: {e:#}");
                Vec::new()
            }
        }
    }
}

fn add_dict_lines(builder: &mut G2pDictionaryBuilder, text: &str, config: &G2pPackConfig) {
    for line in read_lines(text) {
        if line.starts_with(";;;") {
            continue;
        }
        let parts: Vec<&str> = line.trim().split("  ").collect();
        if parts.len() != 2 {
            continue;
        }
        let symbols: Vec<String> =
            split_whitespace_keep_empty(parts[1]).into_iter().map(|s| (config.prep_phoneme)(s)).collect();
        builder.add_entry(&(config.prep_grapheme)(parts[0]), symbols);
    }
}

/// Greedy decoding: `t` walks the source while the model emits phonemes; the start token advances `t`.
fn run_model(session: &mut Session, src: &[i32]) -> anyhow::Result<Vec<i32>> {
    let src_length = src.len() as i32;
    let mut tgt = vec![START_TOKEN];
    let mut t = 0i32;
    while t < src_length && tgt.len() < MAX_TARGET_LENGTH {
        let inputs = ort::inputs![
            "src" => Tensor::from_array(([1usize, src.len()], src.to_vec()))?,
            "tgt" => Tensor::from_array(([1usize, tgt.len()], tgt.clone()))?,
            "t" => Tensor::from_array(([1usize], vec![t]))?,
        ];
        let outputs = session.run(inputs)?;
        let (_, pred) = outputs[0].try_extract_tensor::<i32>()?;
        let pred = pred[0];
        if pred != START_TOKEN {
            tgt.push(pred);
        } else {
            t += 1;
        }
    }
    Ok(tgt.split_off(1))
}

impl G2p for G2pPack {
    fn is_valid_symbol(&self, symbol: &str) -> bool {
        self.dict.is_valid_symbol(symbol)
    }

    fn is_vowel(&self, symbol: &str) -> bool {
        self.dict.is_vowel(symbol)
    }

    fn is_glide(&self, symbol: &str) -> bool {
        self.dict.is_glide(symbol)
    }

    fn query(&self, grapheme: &str) -> Option<Vec<String>> {
        if grapheme.is_empty() || ALL_PUNCT.is_match(grapheme) {
            return None;
        }
        if let Some(phonemes) = self.dict.query(grapheme) {
            return Some(phonemes);
        }
        if let Some(cached) = self.pred_cache.lock().get(grapheme) {
            return Some(cached.clone());
        }
        let phonemes = self.predict(grapheme);
        if phonemes.is_empty() {
            return None;
        }
        self.pred_cache.lock().insert(grapheme.to_string(), phonemes.clone());
        Some(phonemes)
    }

    fn unpack_hint(&self, hint: &str, separator: char) -> Option<Vec<String>> {
        self.dict.unpack_hint(hint, separator)
    }
}
