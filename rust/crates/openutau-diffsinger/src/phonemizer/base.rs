//! `DiffSingerBasePhonemizer`, `DiffSingerG2pPhonemizer` and the language phonemizers built on them:
//! a linguistic encoder and a duration model in `<voicebank>/dsdur` time the phonemes of each phrase.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context};
use indexmap::IndexMap;
use once_cell::sync::OnceCell;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, USubbank};
use openutau_core::util::preferences;
use openutau_ml::onnx::OnnxRunnerChoice;
use openutau_phonemizers::base::machine_learning::PartResults;
use openutau_phonemizers::base::{attr_at, chinese, korean};
use openutau_phonemizers::g2p::{self, G2p, G2pDictionary, G2pDictionaryData, G2pFallbacks, G2pRef, G2pRemapper};
use openutau_phonemizers::pinyin::JYUTPING;
use openutau_phonemizers::util::{split_whitespace_keep_empty, to_lower_invariant};
use serde_yaml::Value;
use xxhash_rust::xxh64::xxh64;

use super::language_g2p::{romanize_kana, FinnishG2p, RuleBasedFilipinoG2p};
use super::{connected_phrases, is_same_singer, stretch, with_lead_lyrics, PartDriver};
use crate::cache::DiffSingerCache;
use crate::config::DsConfig;
use crate::speaker::SpeakerEmbedManager;
use crate::tensor::{self, NamedTensor, OnnxModel};
use crate::utils;

#[derive(Clone, Copy)]
pub(super) enum Romanizer {
    None,
    Pinyin,
    Jyutping,
    Kana,
}

/// `DiffSingerG2pPhonemizer.LoadBaseG2p` with the symbols it produces.
pub(super) struct BaseG2p {
    load: fn() -> G2pRef,
    vowels: &'static [&'static str],
    consonants: &'static [&'static str],
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Behaviour {
    Standard,
    /// `DiffSingerARPAPlusEnglishPhonemizer.Process`.
    EnglishPlus,
    /// `DiffSingerKoreanPhonemizer.SetUp`.
    Korean,
}

/// What a C# subclass overrides, and its `[Phonemizer]` attribute.
pub(super) struct Language {
    pub class_name: &'static str,
    pub name: &'static str,
    pub tag: &'static str,
    pub author: &'static str,
    pub language: &'static str,
    dictionary: &'static str,
    pub code: &'static str,
    romanizer: Romanizer,
    base_g2p: Option<BaseG2p>,
    behaviour: Behaviour,
}

const fn language(
    class_name: &'static str,
    name: &'static str,
    tag: &'static str,
    author: &'static str,
    language: &'static str,
    dictionary: &'static str,
    code: &'static str,
) -> Language {
    Language {
        class_name,
        name,
        tag,
        author,
        language,
        dictionary,
        code,
        romanizer: Romanizer::None,
        base_g2p: None,
        behaviour: Behaviour::Standard,
    }
}

const fn with_g2p(
    language: Language,
    load: fn() -> G2pRef,
    vowels: &'static [&'static str],
    consonants: &'static [&'static str],
) -> Language {
    Language { base_g2p: Some(BaseG2p { load, vowels, consonants }), ..language }
}

const fn with_romanizer(language: Language, romanizer: Romanizer) -> Language {
    Language { romanizer, ..language }
}

const fn with_behaviour(language: Language, behaviour: Behaviour) -> Language {
    Language { behaviour, ..language }
}

fn finnish_g2p() -> G2pRef {
    Arc::new(FinnishG2p)
}

fn rule_based_filipino_g2p() -> G2pRef {
    Arc::new(RuleBasedFilipinoG2p)
}

pub(super) static LANGUAGES: &[Language] = &[
    language("DiffSingerPhonemizer", "DiffSinger Phonemizer", "DIFFS", "", "", "dsdict.yaml", ""),
    with_behaviour(
        with_g2p(
            language(
                "DiffSingerARPAPlusEnglishPhonemizer",
                "DiffSinger English+ Phonemizer",
                "DIFFS EN+",
                "Cadlaxa",
                "EN",
                "dsdict-en.yaml",
                "en",
            ),
            g2p::arpabet_plus_g2p,
            &["aa", "ae", "ah", "ao", "aw", "ax", "ay", "eh", "er", "ey", "ih", "iy", "ow", "oy", "uh", "uw"],
            &[
                "b", "ch", "d", "dh", "dr", "dx", "f", "g", "hh", "jh", "k", "l", "m", "n", "ng", "p", "q", "r", "s", "sh",
                "t", "th", "tr", "v", "w", "y", "z", "zh",
            ],
        ),
        Behaviour::EnglishPlus,
    ),
    with_romanizer(
        language("DiffSingerChinesePhonemizer", "DiffSinger Chinese Phonemizer", "DIFFS ZH", "", "ZH", "dsdict-zh.yaml", "zh"),
        Romanizer::Pinyin,
    ),
    with_g2p(
        language("DiffSingerEnglishPhonemizer", "DiffSinger English Phonemizer", "DIFFS EN", "", "EN", "dsdict-en.yaml", "en"),
        g2p::arpabet_g2p,
        &["aa", "ae", "ah", "ao", "aw", "ay", "eh", "er", "ey", "ih", "iy", "ow", "oy", "uh", "uw"],
        &[
            "b", "ch", "d", "dh", "f", "g", "hh", "jh", "k", "l", "m", "n", "ng", "p", "r", "s", "sh", "t", "th", "v", "w",
            "y", "z", "zh",
        ],
    ),
    with_g2p(
        language(
            "DiffSingerFilipinoPhonemizer",
            "DiffSinger Filipino Phonemizer",
            "DIFFS FIL",
            "julieraptor",
            "FIL",
            "dsdict-fil.yaml",
            "fil",
        ),
        g2p::filipino_g2p,
        &["a", "e", "i", "o", "u"],
        &[
            "q", "b", "d", "dy", "f", "g", "H", "hh", "j", "k", "l", "m", "n", "ng", "ny", "p", "dx", "s", "sy", "t", "th",
            "ch", "v", "w", "z",
        ],
    ),
    with_g2p(
        language("DiffSingerFinnishPhonemizer", "DiffSinger Finnish Phonemizer", "DIFFS FI", "Superbox", "FI", "dsdict-fi.yaml", "fi"),
        finnish_g2p,
        &["a", "e", "i", "o", "u", "y", "ae", "oe"],
        &["ng", "sh", "m", "n", "p", "t", "d", "k", "s", "h", "v", "l", "j", "r", "f", "b", "g", "z", "q"],
    ),
    with_g2p(
        language(
            "DiffSingerFrenchMillfeuillePhonemizer",
            "DiffSinger French Millefeuille Phonemizer",
            "DIFFS FR MILLE",
            "",
            "FR",
            "dsdict-fr-millefeuille.yaml",
            "fr",
        ),
        g2p::french_millefeuille_g2p,
        &["ah", "eh", "ae", "ee", "oe", "ih", "oh", "oo", "ou", "uh", "en", "in", "on"],
        &[
            "y", "w", "f", "k", "p", "s", "sh", "t", "h", "b", "d", "g", "l", "m", "n", "r", "v", "z", "j", "ng", "q", "uy",
            "vf", "cl",
        ],
    ),
    with_g2p(
        language(
            "DiDiffSingerGermanMarzipanPhonemizerr",
            "DiffSinger German Marzipan Phonemizer",
            "DIFFS DE MARZ",
            "",
            "DE",
            "dsdict-de-marzipan.yaml",
            "de",
        ),
        g2p::german_marzipan_g2p,
        &["a", "er", "eh", "e", "ih", "i", "uh", "u", "oh", "o", "ueh", "ue", "oeh", "oe", "ex", "ei", "au", "eu"],
        &[
            "j", "p", "t", "k", "f", "s", "sh", "ch", "xh", "h", "pf", "ts", "tsh", "th", "m", "n", "ng", "b", "d", "g", "v",
            "z", "l", "r", "dsh", "zh", "rh", "rr", "rx", "dh", "q", "vf", "cl",
        ],
    ),
    with_g2p(
        language("DiffSingerGermanPhonemizer", "DiffSinger German Phonemizer", "DIFFS DE", "", "DE", "dsdict-de.yaml", "de"),
        g2p::german_g2p,
        &[
            "aa", "ae", "ah", "ao", "aw", "ax", "ay", "ee", "eh", "er", "ex", "ih", "iy", "oe", "ohh", "ooh", "oy", "ue", "uh",
            "uw", "yy",
        ],
        &[
            "b", "cc", "ch", "d", "dh", "f", "g", "hh", "jh", "k", "l", "m", "n", "ng", "p", "pf", "q", "r", "rr", "s", "sh",
            "t", "th", "ts", "v", "w", "x", "y", "z", "zh",
        ],
    ),
    with_g2p(
        language("DiffSingerItalianPhonemizer", "DiffSinger Italian Phonemizer", "DIFFS IT", "", "IT", "dsdict-it.yaml", "it"),
        g2p::italian_g2p,
        &["a", "e", "EE", "i", "o", "OO", "u"],
        &[
            "b", "d", "dz", "dZZ", "f", "g", "j", "JJ", "k", "l", "LL", "m", "n", "nf", "ng", "p", "r", "s", "SS", "t", "ts",
            "tSS", "v", "w", "z",
        ],
    ),
    with_romanizer(
        language("DiffSingerJapanesePhonemizer", "DiffSinger Japanese Phonemizer", "DIFFS JA", "", "JA", "dsdict-ja.yaml", "ja"),
        Romanizer::Kana,
    ),
    with_romanizer(
        language(
            "DiffSingerJyutpingPhonemizer",
            "DiffSinger Jyutping Phonemizer",
            "DIFFS ZH-YUE",
            "",
            "ZH-YUE",
            "dsdict-zh-yue.yaml",
            "yue",
        ),
        Romanizer::Jyutping,
    ),
    with_g2p(
        language(
            "DiffSingerKoreanG2PPhonemizer",
            "DiffSinger Korean G2P Phonemizer",
            "DIFFS KO",
            "Cardroid6",
            "KO",
            "dsdict-ko.yaml",
            "ko",
        ),
        g2p::korean_g2p,
        &["a", "e", "eo", "eu", "i", "o", "u", "w", "y"],
        &[
            "K", "L", "M", "N", "NG", "P", "T", "b", "ch", "d", "g", "h", "j", "jj", "k", "kk", "m", "n", "p", "pp", "r", "s",
            "ss", "t", "tt",
        ],
    ),
    with_behaviour(
        language("DiffSingerKoreanPhonemizer", "DiffSinger Korean Phonemizer", "DIFFS KO", "EX3", "KO", "dsdict-ko.yaml", "ko"),
        Behaviour::Korean,
    ),
    with_g2p(
        language("DiffSingerPortuguesePhonemizer", "DiffSinger Portuguese Phonemizer", "DIFFS PT", "", "PT", "dsdict-pt.yaml", "pt"),
        g2p::portuguese_g2p,
        &["E", "O", "a", "a~", "e", "e~", "i", "i~", "o", "o~", "u", "u~"],
        &[
            "J", "L", "R", "S", "X", "Z", "b", "d", "dZ", "f", "g", "j", "j~", "k", "l", "m", "n", "p", "r", "s", "t", "tS",
            "v", "w", "w~", "z",
        ],
    ),
    with_g2p(
        language(
            "DiffSingerRuleBasedFilipinoPhonemizer",
            "DiffSinger Rule-based Filipino Phonemizer",
            "DIFFS FIL",
            "UtaUtaUtau",
            "FIL",
            "dsdict-fil.yaml",
            "fil",
        ),
        rule_based_filipino_g2p,
        &["a", "e", "i", "o", "u"],
        &[
            "m", "n", "ng", "p", "t", "ty", "k", "q", "b", "d", "dy", "g", "s", "sy", "h", "l", "y", "Y", "w", "W", "r", "vf",
        ],
    ),
    with_g2p(
        language("DiffSingerRussianPhonemizer", "DiffSinger Russian Phonemizer", "DIFFS RU", "", "RU", "dsdict-ru.yaml", "ru"),
        g2p::russian_g2p,
        &["a", "aa", "ay", "ee", "i", "ii", "ja", "je", "jo", "ju", "oo", "u", "uj", "uu", "y", "yy"],
        &[
            "b", "bb", "c", "ch", "d", "dd", "f", "ff", "g", "gg", "h", "hh", "j", "k", "kk", "l", "ll", "m", "mm", "n", "nn",
            "p", "pp", "r", "rr", "s", "sch", "sh", "ss", "t", "tt", "v", "vv", "z", "zh", "zz",
        ],
    ),
    with_g2p(
        language("DiffSingerSpanishPhonemizer", "DiffSinger Spanish Phonemizer", "DIFFS ES", "", "ES", "dsdict-es.yaml", "es"),
        g2p::spanish_g2p,
        &["a", "e", "i", "o", "u"],
        &[
            "b", "B", "ch", "d", "D", "f", "g", "G", "gn", "I", "k", "l", "ll", "m", "n", "p", "r", "rr", "s", "t", "U", "w",
            "x", "y", "Y", "z",
        ],
    ),
    with_g2p(
        language("DiffSingerUkrainianPhonemizer", "DiffSinger Ukrainian Phonemizer", "DIFFS UK", "", "UK", "dsdict-uk.yaml", "uk"),
        g2p::ukrainian_g2p,
        &["a", "e", "i", "o", "u", "y"],
        &[
            "b", "bj", "c", "ch", "cj", "d", "dj", "f", "fj", "g", "gh", "ghj", "gj", "h", "hj", "j", "k", "kj", "l", "lj",
            "m", "mj", "n", "nj", "p", "pj", "r", "rj", "s", "sh", "shj", "sj", "t", "tj", "v", "vj", "z", "zh", "zhj", "zj",
        ],
    ),
];

const DEFAULT_PAUSE: &str = "SP";

/// Padding before the first note of a phrase for its leading consonants.
const PADDING_MS: f32 = 500.0;

/// The `dsdur` folder of a voicebank, loaded by `SetSinger`.
struct DurationModel {
    singer: SingerRef,
    root_path: PathBuf,
    config: DsConfig,
    language_ids: HashMap<String, i64>,
    phoneme_tokens: IndexMap<String, i64>,
    g2p: G2pRef,
    /// `DiffSingerG2pPhonemizer.phonemeSymbols`: symbol to is-vowel; empty without a base G2p.
    phoneme_symbols: HashMap<String, bool>,
    linguistic_hash: u64,
    linguistic_model: OnnxModel,
    duration_hash: u64,
    duration_model: OnnxModel,
    speaker_embed_manager: OnceCell<SpeakerEmbedManager>,
}

#[derive(Clone)]
struct DsPhoneme {
    symbol: String,
    speaker: String,
}

/// `phonemesPerNote`: the phonemes from a note's position up to the next note.
struct NotePhonemes {
    position: i32,
    tone: i32,
    phonemes: Vec<DsPhoneme>,
}

impl DurationModel {
    fn load(singer: SingerRef, language: &Language) -> anyhow::Result<DurationModel> {
        let location = singer.location();
        if location.is_empty() {
            bail!("Singer location is null.");
        }
        let root_path = Path::new(&location).join("dsdur");

        let config_path = root_path.join("dsconfig.yaml");
        let config = utils::read_utf8(&config_path)
            .and_then(|text| DsConfig::parse(&text))
            .with_context(|| format!("Failed to load {}", config_path.display()))?;
        let mut language_ids = HashMap::new();
        if config.use_lang_id {
            let Some(languages) = &config.languages else {
                bail!("\"languages\" field is not specified in dsconfig.yaml");
            };
            let path = root_path.join(languages);
            language_ids = utils::load_language_ids(&path).with_context(|| format!("Failed to load {}", path.display()))?;
        }
        let Some(phonemes) = &config.phonemes else {
            bail!("Configuration key \"phonemes\" is null.");
        };
        let phoneme_tokens = utils::load_phonemes(&root_path.join(phonemes))?;
        let (g2p, phoneme_symbols) = load_g2p(&root_path, language, &phoneme_tokens, config.use_lang_id)?;
        let (linguistic_hash, linguistic_model) = load_model(&root_path, config.linguistic.as_deref())?;
        let (duration_hash, duration_model) = load_model(&root_path, config.dur.as_deref())?;
        Ok(DurationModel {
            singer,
            root_path,
            config,
            language_ids,
            phoneme_tokens,
            g2p,
            phoneme_symbols,
            linguistic_hash,
            linguistic_model,
            duration_hash,
            duration_model,
            speaker_embed_manager: OnceCell::new(),
        })
    }

    /// The phoneme as the voicebank names it, plain or with the language prefix; `None` when the
    /// dictionary or the phoneme list lacks it.
    fn validate_phoneme(&self, phoneme: &str, language_code: &str) -> Option<String> {
        let is_supported = |symbol: &str| self.g2p.is_valid_symbol(symbol) && self.phoneme_tokens.contains_key(symbol);
        if is_supported(phoneme) {
            return Some(phoneme.to_string());
        }
        if !language_code.is_empty() {
            let with_language = format!("{language_code}/{phoneme}");
            if is_supported(&with_language) {
                return Some(with_language);
            }
        }
        None
    }

    /// Symbols of a phonetic hint, with the symbols that were dropped.
    fn parse_phonetic_hint(&self, hint: &str, language_code: &str) -> (Vec<String>, Vec<String>) {
        let mut symbols = Vec::new();
        let mut rejected = Vec::new();
        for part in split_whitespace_keep_empty(hint) {
            match self.validate_phoneme(part, language_code) {
                Some(symbol) => symbols.push(symbol),
                None => rejected.push(part.to_string()),
            }
        }
        (symbols, rejected)
    }

    /// `GetSymbols`: the phonetic hint, else the dictionary entry of the lyric (as typed, then in lower
    /// case), else the lyric read as a phonetic hint.
    fn symbols(&self, note: &Note, language_code: &str) -> (Vec<String>, Vec<String>) {
        if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            return self.parse_phonetic_hint(hint, language_code);
        }
        if let Some(symbols) = self.g2p.query(&note.lyric).or_else(|| self.g2p.query(&to_lower_invariant(&note.lyric))) {
            return (symbols, Vec::new());
        }
        self.parse_phonetic_hint(&note.lyric, language_code)
    }

    /// `GetSpeakerAtIndex`: the suffix of the subbank of the phoneme's voice color and the note's
    /// tone, else of the voice color, else of the first subbank.
    fn speaker_at_index(&self, subbanks: &[Arc<USubbank>], note: &Note, index: i32) -> anyhow::Result<String> {
        if self.config.speakers.is_none() {
            return Ok(String::new());
        }
        let color = attr_at(note, index).voice_color;
        let has_color = |subbank: &&Arc<USubbank>| color.as_deref() == Some(subbank.color.as_str());
        let speaker = subbanks
            .iter()
            .find(|subbank| has_color(subbank) && subbank.tone_set.contains(&note.tone))
            .or_else(|| subbanks.iter().find(has_color))
            .or_else(|| subbanks.first());
        match speaker {
            Some(subbank) => Ok(subbank.suffix.clone()),
            None => bail!(
                "No subbanks defined for singer \"{}\". Please check the singer's configuration.",
                self.singer.name()
            ),
        }
    }

    fn speaker_embed_manager(&self) -> &SpeakerEmbedManager {
        self.speaker_embed_manager.get_or_init(|| SpeakerEmbedManager::new(&self.config, &self.root_path))
    }

    fn tokenize(&self, phoneme: &str) -> anyhow::Result<i64> {
        self.phoneme_tokens.get(phoneme).copied().ok_or_else(|| {
            let phonemes = self.root_path.join(self.config.phonemes.as_deref().unwrap_or_default());
            anyhow!("Phoneme \"{phoneme}\" isn't supported by duration model. Please check {}", phonemes.display())
        })
    }

    fn run_cached(model: &OnnxModel, hash: u64, inputs: &[NamedTensor], use_cache: bool) -> anyhow::Result<Vec<NamedTensor>> {
        model.verify_input_names(inputs)?;
        let cache = use_cache.then(|| DiffSingerCache::new(hash, inputs));
        if let Some(outputs) = cache.as_ref().map(DiffSingerCache::load).transpose()?.flatten() {
            return Ok(outputs);
        }
        let outputs = model.run(inputs)?;
        if let Some(cache) = &cache {
            cache.save(&outputs)?;
        }
        Ok(outputs)
    }

    /// `ProcessPart`: encodes the phrase, predicts the phoneme durations and fits them between the
    /// note positions.
    fn process_part(
        &self,
        language: &Language,
        phrase: &[Vec<Note>],
        ctx: &PhonemizerContext,
        results: &mut PartResults,
    ) -> anyhow::Result<()> {
        let frame_ms = self.config.frame_ms();
        let use_cache = preferences::get().diff_singer_tensor_cache;
        let subbanks = self.singer.subbanks();
        let first_note = &phrase[0][0];
        let last_note = phrase.last().and_then(|word| word.last()).expect("phrases are not empty");

        let mut phrase_phonemes = vec![NotePhonemes {
            position: -1,
            tone: first_note.tone,
            phonemes: vec![DsPhoneme { symbol: DEFAULT_PAUSE.into(), speaker: self.speaker_at_index(&subbanks, first_note, 0)? }],
        }];
        let mut note_ph_index = vec![1usize];
        let mut word_found = vec![false; phrase.len()];
        for (word_index, word) in phrase.iter().enumerate() {
            let (raw_symbols, mut rejected) = self.symbols(&word[0], language.code);
            let (mut symbols, unsupported): (Vec<String>, Vec<String>) =
                raw_symbols.into_iter().partition(|s| self.phoneme_tokens.contains_key(s));
            rejected.extend(unsupported);
            if !rejected.is_empty() {
                results.unrecognized_lyrics.insert(word[0].position, rejected.join(" "));
            } else if symbols.is_empty() {
                results.unrecognized_lyrics.insert(word[0].position, word[0].lyric.clone());
            }
            word_found[word_index] = !symbols.is_empty();
            if symbols.is_empty() {
                symbols = vec![DEFAULT_PAUSE.into()];
            }

            let word_phonemes = process_word(self.g2p.as_ref(), word, &symbols, |index| {
                self.speaker_at_index(&subbanks, &word[0], index as i32)
            })?;
            let phoneme_count: usize = word_phonemes.iter().map(|n| n.phonemes.len()).sum();
            let mut word_phonemes = word_phonemes.into_iter();
            let leading = word_phonemes.next().expect("a word starts with its leading consonants");
            phrase_phonemes.last_mut().unwrap().phonemes.extend(leading.phonemes);
            phrase_phonemes.extend(word_phonemes);
            note_ph_index.push(note_ph_index.last().unwrap() + phoneme_count);
        }
        phrase_phonemes.push(NotePhonemes { position: last_note.end(), tone: last_note.tone, phonemes: Vec::new() });
        phrase_phonemes[0].position = ctx.ms_to_tick(ctx.tick_to_ms(phrase_phonemes[1].position) - PADDING_MS as f64);

        let phones: Vec<&DsPhoneme> = phrase_phonemes.iter().flat_map(|n| &n.phonemes).collect();
        let tokens = phones.iter().map(|p| self.tokenize(&p.symbol)).collect::<anyhow::Result<Vec<i64>>>()?;
        let word_div: Vec<i64> = phrase_phonemes[..phrase_phonemes.len() - 1].iter().map(|n| n.phonemes.len() as i64).collect();
        let word_dur_ms = phrase_phonemes.windows(2).map(|pair| ctx.tick_to_ms(pair[1].position) - ctx.tick_to_ms(pair[0].position));
        let word_dur: Vec<i64> =
            utils::durations_ms_to_frames(word_dur_ms, frame_ms as f64)?.into_iter().map(i64::from).collect();
        let word_div = NamedTensor::int64_row("word_div", word_div);
        let word_dur = NamedTensor::int64_row("word_dur", word_dur);

        let mut linguistic_inputs = vec![NamedTensor::int64_row("tokens", tokens), word_div.clone(), word_dur.clone()];
        if self.config.use_lang_id {
            let language_ids = phones
                .iter()
                .map(|p| self.language_ids.get(utils::phoneme_language(&p.symbol)).copied().unwrap_or(0))
                .collect();
            linguistic_inputs.push(NamedTensor::int64_row("languages", language_ids));
        }
        let linguistic_outputs = Self::run_cached(&self.linguistic_model, self.linguistic_hash, &linguistic_inputs, use_cache)?;
        let encoder_out = tensor::find(&linguistic_outputs, "encoder_out")?.clone();
        let x_masks = tensor::find(&linguistic_outputs, "x_masks")?.clone();

        let ph_midi = phrase_phonemes.iter().flat_map(|n| std::iter::repeat_n(n.tone as i64, n.phonemes.len())).collect();
        let mut duration_inputs = vec![encoder_out, x_masks, NamedTensor::int64_row("ph_midi", ph_midi)];
        // Absolute duration models take no word inputs. Without `dur_type` the graph decides, so
        // voicebanks from before the key keep working.
        let feed_word_inputs = match self.config.dur_type.as_deref() {
            Some("rel") => true,
            None | Some("") => self.duration_model.input_names().iter().any(|name| name == "word_div"),
            Some(_) => false,
        };
        if feed_word_inputs {
            duration_inputs.push(word_div);
            duration_inputs.push(word_dur);
        }
        if self.config.speakers.is_some() {
            let speakers: Vec<String> = phones.iter().map(|p| p.speaker.clone()).collect();
            duration_inputs.push(self.speaker_embed_manager().phrase_speaker_embed_by_phone("spk_embed", &speakers)?);
        }
        let duration_outputs = Self::run_cached(&self.duration_model, self.duration_hash, &duration_inputs, use_cache)?;
        let duration_frames: Vec<f64> = duration_outputs
            .first()
            .ok_or_else(|| anyhow!("The duration model returned no output."))?
            .as_float()?
            .iter()
            .map(|&d| d as f64)
            .collect();
        if duration_frames.len() < phones.len() {
            bail!("The duration model returned {} durations for {} phonemes.", duration_frames.len(), phones.len());
        }

        // (index of the phoneme aligned to a note, ms position of the note)
        let mut align_points = Vec::with_capacity(phrase_phonemes.len() - 1);
        let mut phoneme_index = 0;
        for (current, next) in phrase_phonemes.iter().zip(&phrase_phonemes[1..]) {
            phoneme_index += current.phonemes.len();
            align_points.push((phoneme_index, ctx.tick_to_ms(next.position)));
        }
        // The leading consonants keep their predicted length; the opening pause is not positioned.
        let mut positions = stretch(&duration_frames[1..align_points[0].0], frame_ms as f64, align_points[0].1);
        for (current, next) in align_points.iter().zip(&align_points[1..]) {
            let group = &duration_frames[current.0..next.0];
            let ratio = (next.1 - current.1) / group.iter().sum::<f64>();
            positions.extend(stretch(group, ratio, next.1));
        }

        for (word_index, word) in phrase.iter().enumerate() {
            if !word_found[word_index] {
                results.phonemes.insert(word[0].position, Vec::new());
                continue;
            }
            if word[0].lyric.starts_with('+') {
                continue;
            }
            let note_ms = ctx.tick_to_ms(word[0].position);
            let note_phonemes = (note_ph_index[word_index]..note_ph_index[word_index + 1])
                .filter(|&ph_index| !phones[ph_index].symbol.is_empty())
                .map(|ph_index| {
                    (phones[ph_index].symbol.clone(), ctx.time_axis.ticks_between_ms_pos(note_ms, positions[ph_index - 1]))
                })
                .collect();
            results.phonemes.insert(word[0].position, note_phonemes);
        }
        Ok(())
    }
}

fn load_model(root_path: &Path, file: Option<&str>) -> anyhow::Result<(u64, OnnxModel)> {
    let path = root_path.join(file.unwrap_or_default());
    let load = || -> anyhow::Result<(u64, OnnxModel)> {
        let bytes = std::fs::read(&path)?;
        Ok((xxh64(&bytes, 0), OnnxModel::from_memory(&bytes, OnnxRunnerChoice::Cpu)?))
    };
    load().with_context(|| format!("Failed to load {}", path.display()))
}

/// The voicebank's dictionary, then (for languages with a built-in G2p) the built-in G2p renamed by
/// the dictionary's `replacements`. Also returns the symbol types the English+ phonemizer checks.
fn load_g2p(
    root_path: &Path,
    language: &Language,
    phoneme_tokens: &IndexMap<String, i64>,
    use_lang_id: bool,
) -> anyhow::Result<(G2pRef, HashMap<String, bool>)> {
    let dictionary_names = [language.dictionary, "dsdict.yaml"];
    let Some(dictionary_path) = dictionary_names.iter().map(|name| root_path.join(name)).find(|path| path.is_file()) else {
        let tried: Vec<String> = dictionary_names.iter().map(|name| root_path.join(name).display().to_string()).collect();
        bail!("No dictionary file found. Tried: {}", tried.join(", "));
    };
    let mut builder = G2pDictionary::builder();

    let Some(base) = &language.base_g2p else {
        builder.load(&utils::read_utf8(&dictionary_path)?)?;
        builder.add_symbol("SP", true).add_symbol("AP", true);
        let dictionary: G2pRef = Arc::new(builder.build());
        let g2p: G2pRef = Arc::new(G2pFallbacks::new(vec![dictionary]));
        return Ok((g2p, HashMap::new()));
    };

    let (data, mut replacements) = utils::read_utf8(&dictionary_path)
        .and_then(|text| parse_dictionary(&text))
        .with_context(|| format!("Failed to load {}", dictionary_path.display()))?;
    builder.load_data(&data);
    // Every dictionary symbol counts as a vowel here, whatever its type, as in C#.
    let mut phoneme_symbols: HashMap<String, bool> =
        data.symbols.iter().map(|symbol| (symbol.symbol.trim().to_string(), true)).collect();
    builder.add_symbol("SP", true).add_symbol("AP", true);
    let dictionary: G2pRef = Arc::new(builder.build());

    let base_g2p = (base.load)();
    for vowel in base.vowels {
        phoneme_symbols.insert(vowel.to_string(), true);
    }
    for consonant in base.consonants {
        phoneme_symbols.insert(consonant.to_string(), false);
    }
    if !language.code.is_empty() {
        // Multi-dictionary voicebanks name the built-in G2p's phonemes `<language code>/<phoneme>`.
        for phoneme in base.vowels.iter().chain(base.consonants) {
            if replacements.contains_key(*phoneme) {
                continue;
            }
            let prefixed = format!("{}/{phoneme}", language.code);
            let target = if phoneme_tokens.contains_key(&prefixed) {
                prefixed
            } else if phoneme_tokens.contains_key(*phoneme) || !use_lang_id {
                phoneme.to_string()
            } else {
                prefixed
            };
            replacements.insert(phoneme.to_string(), target);
        }
    }
    for (from, to) in &replacements {
        if base_g2p.is_valid_symbol(to) {
            phoneme_symbols.insert(from.clone(), base_g2p.is_vowel(to));
        }
    }
    let remapper: G2pRef = Arc::new(G2pRemapper::new(base_g2p, phoneme_symbols.clone(), replacements, None));
    let g2p: G2pRef = Arc::new(G2pFallbacks::new(vec![dictionary, remapper]));
    Ok((g2p, phoneme_symbols))
}

/// `DiffSingerG2pDictionaryData`: the dictionary and its `replacements` of `from` and `to`.
fn parse_dictionary(text: &str) -> anyhow::Result<(G2pDictionaryData, HashMap<String, String>)> {
    let doc: Value = if text.trim().is_empty() { Value::Null } else { serde_yaml::from_str(text)? };
    let data = G2pDictionaryData::from_value(&doc);
    let replacements = doc
        .get("replacements")
        .and_then(Value::as_sequence)
        .map(|replacements| {
            replacements
                .iter()
                .filter_map(|r| Some((scalar(r.get("from")?)?, scalar(r.get("to")?)?)))
                .collect()
        })
        .unwrap_or_default();
    Ok((data, replacements))
}

/// YamlDotNet reads any scalar into a string field.
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// `ProcessWord`: splits a word's phonemes between its notes. A vowel (or the glide in front of it
/// after a consonant) starts the next note; the first group holds the consonants before the first
/// note. Vowel extension notes ("+~", "+*") take no phonemes.
fn process_word(
    g2p: &dyn G2p,
    notes: &[Note],
    symbols: &[String],
    speaker_at_index: impl Fn(usize) -> anyhow::Result<String>,
) -> anyhow::Result<Vec<NotePhonemes>> {
    if let Some(symbol) = symbols.iter().find(|s| !g2p.is_valid_symbol(s)) {
        bail!(
            "Type definition of symbol \"{symbol}\" not found. Consider adding it to dsdict.yaml (or dsdict-<lang>.yaml) of the phonemizer."
        );
    }
    let phonemes = symbols
        .iter()
        .enumerate()
        .map(|(index, symbol)| Ok(DsPhoneme { symbol: symbol.clone(), speaker: speaker_at_index(index)? }))
        .collect::<anyhow::Result<Vec<DsPhoneme>>>()?;
    let is_vowel: Vec<bool> = symbols.iter().map(|s| g2p.is_vowel(s)).collect();
    let is_glide: Vec<bool> = symbols.iter().map(|s| g2p.is_glide(s)).collect();
    let non_extension_notes: Vec<&Note> =
        notes.iter().filter(|n| !n.lyric.starts_with("+~") && !n.lyric.starts_with("+*")).collect();

    let mut is_start = vec![false; phonemes.len()];
    if !is_vowel.iter().any(|&v| v) {
        is_start[0] = true;
    }
    for i in 0..phonemes.len() {
        if is_vowel[i] {
            if i >= 2 && is_glide[i - 1] && !is_vowel[i - 2] {
                is_start[i - 1] = true;
            } else {
                is_start[i] = true;
            }
        }
    }

    let mut word_phonemes = vec![NotePhonemes { position: -1, tone: notes[0].tone, phonemes: Vec::new() }];
    let mut note_index = 0;
    for (phoneme, starts_note) in phonemes.into_iter().zip(is_start) {
        if starts_note && note_index < non_extension_notes.len() {
            let note = non_extension_notes[note_index];
            word_phonemes.push(NotePhonemes { position: note.position, tone: note.tone, phonemes: Vec::new() });
            note_index += 1;
        }
        word_phonemes.last_mut().unwrap().phonemes.push(phoneme);
    }
    Ok(word_phonemes)
}

fn romanize(romanizer: Romanizer, lyrics: Vec<String>) -> Vec<String> {
    match romanizer {
        Romanizer::None => lyrics,
        Romanizer::Pinyin => chinese::romanize(&lyrics),
        Romanizer::Jyutping => JYUTPING.hanzi_to_pinyin(&lyrics),
        Romanizer::Kana => romanize_kana(&lyrics),
    }
}

/// A DiffSinger phonemizer of one language.
pub struct DiffSingerPhonemizer {
    language: &'static Language,
    singer: Option<SingerRef>,
    model: Option<DurationModel>,
    driver: PartDriver,
}

impl DiffSingerPhonemizer {
    pub(super) fn new(language: &'static Language) -> DiffSingerPhonemizer {
        DiffSingerPhonemizer { language, singer: None, model: None, driver: PartDriver::default() }
    }

    fn has_phoneme(&self, phoneme: &str) -> bool {
        self.model.as_ref().is_some_and(|model| model.phoneme_symbols.contains_key(phoneme))
    }

    /// `DiffSingerARPAPlusEnglishPhonemizer.Process`: "-" and "br" are pauses, "n dx" merges into
    /// "n", and glottal stops and schwas fall back to the symbols the voicebank has.
    fn process_english_plus(&self, notes: &[Note], prev_neighbour: Option<&Note>) -> anyhow::Result<PhonemizerResult> {
        match notes[0].lyric.as_str() {
            "-" => return Ok(PhonemizerResult::simple("SP")),
            "br" => return Ok(PhonemizerResult::simple("AP")),
            _ => {}
        }
        let Some(phonemes) = self.driver.results.phonemes.get(&notes[0].position) else {
            bail!("Result not found in the part");
        };
        let language = format!("{}/", self.language.code);
        let (language_n, language_dx) = (format!("{language}n"), format!("{language}dx"));
        let mut processed = Vec::with_capacity(phonemes.len());
        let mut i = 0;
        while i < phonemes.len() {
            let (symbol, position) = &phonemes[i];
            let next = phonemes.get(i + 1).map(|(s, _)| s.as_str());
            let merges_language_n_dx = *symbol == language_n
                && self.has_phoneme(&language_n)
                && next == Some(language_dx.as_str())
                && self.has_phoneme(&language_dx);
            let merges_n_dx = symbol == "n"
                && self.has_phoneme("n")
                && next == Some("dx")
                && self.has_phoneme("dx")
                && !self.has_phoneme(&language_n)
                && !self.has_phoneme(&language_dx);
            if merges_language_n_dx || merges_n_dx {
                processed.push(Phoneme::new(symbol.clone(), *position));
                i += 2;
                continue;
            }
            let replacement = self.english_plus_replacement(symbol, &language, prev_neighbour);
            processed.push(Phoneme::new(replacement.unwrap_or_else(|| symbol.clone()), *position));
            i += 1;
        }
        Ok(PhonemizerResult { phonemes: processed })
    }

    /// `ShouldReplacePhoneme`.
    fn english_plus_replacement(&self, phoneme: &str, language: &str, prev_neighbour: Option<&Note>) -> Option<String> {
        let phrase_start = prev_neighbour.is_none_or(|n| n.lyric.trim().is_empty());
        let is_q = phoneme == format!("{language}q") || phoneme == "q";
        if (phoneme == format!("{language}cl") || !self.has_phoneme("q")) && self.has_phoneme("vf") && phrase_start {
            return Some("vf".into());
        }
        if is_q && self.has_phoneme("vf") && phrase_start {
            return Some("vf".into());
        }
        if is_q && self.has_phoneme("cl") {
            return Some("cl".into());
        }
        if phoneme == format!("{language}q") && !self.has_phoneme("cl") {
            return Some("q".into());
        }
        if phoneme == "ax" && !self.has_phoneme("ax") {
            return Some(phoneme.into());
        }
        if phoneme == format!("{language}ax") && !self.has_phoneme(&format!("{language}ax")) {
            return Some(format!("{language}ah"));
        }
        None
    }
}

impl Phonemizer for DiffSingerPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        if self.model.is_some() && is_same_singer(&self.singer, &singer) {
            return Ok(());
        }
        self.model = None;
        self.singer = singer.clone();
        let singer = singer.ok_or_else(|| anyhow!("Singer is null."))?;
        self.model = Some(DurationModel::load(singer, self.language)?);
        Ok(())
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.driver.reset();
        if groups.is_empty() {
            return Ok(());
        }
        let language = self.language;
        let lyrics = romanize(language.romanizer, groups.iter().map(|g| g[0].lyric.clone()).collect());
        let groups = with_lead_lyrics(groups, lyrics);
        let model = self.model.as_ref().ok_or_else(|| anyhow!("The phonemizer has no singer loaded."));
        self.driver.process_phrases(&groups, |phrase, results| match &model {
            Ok(model) => model.process_part(language, phrase, ctx, results),
            Err(e) => bail!("{e}"),
        });

        if language.behaviour == Behaviour::Korean {
            // The romanized pass runs after the plain one without clearing its results, and its
            // errors fail the whole set-up, as in C#.
            let groups = with_lead_lyrics(&groups, korean::romanize_notes(&groups)?);
            let model = model?;
            for phrase in connected_phrases(&groups) {
                model.process_part(language, phrase, ctx, &mut self.driver.results)?;
            }
        }
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        _ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        match self.language.behaviour {
            Behaviour::EnglishPlus => self.process_english_plus(notes, prev_neighbour),
            Behaviour::Standard | Behaviour::Korean => self.driver.result(notes),
        }
    }

    fn clean_up(&mut self) {
        self.driver.results = PartResults::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictionary(symbols: &[(&str, &str)]) -> G2pDictionary {
        let mut builder = G2pDictionary::builder();
        for (symbol, symbol_type) in symbols {
            builder.add_symbol_type(symbol, symbol_type);
        }
        builder.build()
    }

    fn note(lyric: &str, position: i32) -> Note {
        Note { lyric: lyric.into(), position, duration: 480, tone: 60, ..Default::default() }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn layout(word: &[NotePhonemes]) -> Vec<(i32, Vec<&str>)> {
        word.iter().map(|n| (n.position, n.phonemes.iter().map(|p| p.symbol.as_str()).collect())).collect()
    }

    #[test]
    fn each_vowel_starts_the_next_note_of_the_word() {
        let g2p = dictionary(&[("k", "stop"), ("a", "vowel"), ("i", "vowel"), ("t", "stop")]);
        let notes = [note("kait", 0), note("+", 480)];

        let word = process_word(&g2p, &notes, &strings(&["k", "a", "i", "t"]), |_| Ok(String::new())).unwrap();

        assert_eq!(layout(&word), [(-1, vec!["k"]), (0, vec!["a"]), (480, vec!["i", "t"])]);
    }

    #[test]
    fn a_glide_after_a_consonant_starts_the_note_before_its_vowel() {
        let g2p = dictionary(&[("k", "stop"), ("w", "semivowel"), ("a", "vowel")]);

        let word = process_word(&g2p, &[note("kwa", 0)], &strings(&["k", "w", "a"]), |_| Ok(String::new())).unwrap();

        assert_eq!(layout(&word), [(-1, vec!["k"]), (0, vec!["w", "a"])]);
    }

    #[test]
    fn a_word_without_vowels_starts_at_its_first_phoneme() {
        let g2p = dictionary(&[("n", "nasal")]);

        let word = process_word(&g2p, &[note("n", 0)], &strings(&["n"]), |_| Ok(String::new())).unwrap();

        assert_eq!(layout(&word), [(-1, vec![]), (0, vec!["n"])]);
    }

    #[test]
    fn vowel_extension_notes_take_no_phonemes() {
        let g2p = dictionary(&[("a", "vowel"), ("i", "vowel")]);
        let notes = [note("ai", 0), note("+~", 480), note("+", 960)];

        let word = process_word(&g2p, &notes, &strings(&["a", "i"]), |_| Ok(String::new())).unwrap();

        assert_eq!(layout(&word), [(-1, vec![]), (0, vec!["a"]), (960, vec!["i"])]);
    }

    #[test]
    fn a_symbol_without_a_type_fails_the_word() {
        let g2p = dictionary(&[("a", "vowel")]);

        let error = process_word(&g2p, &[note("xa", 0)], &strings(&["x", "a"]), |_| Ok(String::new())).err().unwrap();

        assert_eq!(
            error.to_string(),
            "Type definition of symbol \"x\" not found. Consider adding it to dsdict.yaml (or dsdict-<lang>.yaml) of the phonemizer."
        );
    }

    fn rule_based_filipino() -> &'static Language {
        LANGUAGES.iter().find(|l| l.class_name == "DiffSingerRuleBasedFilipinoPhonemizer").unwrap()
    }

    fn tokens(phonemes: &[&str]) -> IndexMap<String, i64> {
        phonemes.iter().enumerate().map(|(i, p)| (p.to_string(), i as i64)).collect()
    }

    #[test]
    fn builtin_g2p_phonemes_take_the_language_prefix_the_voicebank_uses() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dsdict.yaml"), "symbols:\n- {symbol: fil/a, type: vowel}\n- {symbol: fil/s, type: fricative}\n- {symbol: i, type: vowel}\n- {symbol: l, type: liquid}\n").unwrap();
        let tokens = tokens(&["SP", "fil/a", "fil/s", "i", "l"]);

        let (g2p, symbols) = load_g2p(dir.path(), rule_based_filipino(), &tokens, true).unwrap();

        assert_eq!(g2p.query("sila"), Some(strings(&["fil/s", "i", "l", "fil/a"])));
        assert_eq!(symbols.get("fil/s"), Some(&true));
        assert_eq!(symbols.get("s"), Some(&false));
        assert!(g2p.is_vowel("SP"));
    }

    #[test]
    fn dictionary_replacements_win_over_the_language_prefix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("dsdict-fil.yaml"),
            "symbols:\n- {symbol: ah, type: vowel}\nreplacements:\n- {from: a, to: ah}\n",
        )
        .unwrap();
        let tokens = tokens(&["ah", "fil/s", "fil/i", "fil/l"]);

        let (g2p, _) = load_g2p(dir.path(), rule_based_filipino(), &tokens, false).unwrap();

        assert_eq!(g2p.query("sila"), Some(strings(&["fil/s", "fil/i", "fil/l", "ah"])));
    }

    #[test]
    fn a_missing_dictionary_lists_the_paths_tried() {
        let dir = tempfile::tempdir().unwrap();

        let error = load_g2p(dir.path(), rule_based_filipino(), &IndexMap::new(), false).err().unwrap();

        let expected = format!(
            "No dictionary file found. Tried: {}, {}",
            dir.path().join("dsdict-fil.yaml").display(),
            dir.path().join("dsdict.yaml").display()
        );
        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn the_plain_phonemizer_reads_only_the_voicebank_dictionary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dsdict.yaml"), "symbols:\n- {symbol: a, type: vowel}\nentries:\n- {grapheme: ah, phonemes: [a]}\n")
            .unwrap();

        let (g2p, symbols) = load_g2p(dir.path(), &LANGUAGES[0], &IndexMap::new(), false).unwrap();

        assert_eq!(g2p.query("ah"), Some(strings(&["a"])));
        assert_eq!(g2p.query("sila"), None);
        assert!(symbols.is_empty());
    }
}
