//! What `DsPitch` and `DsVariance` share: the `dsconfig.yaml` of their folder, the phoneme
//! vocabulary, the `dsdict.yaml` symbol types and the linguistic encoder in front of the model.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use indexmap::IndexMap;
use once_cell::sync::OnceCell;
use openutau_core::util::preferences;
use openutau_ml::onnx::OnnxRunnerChoice;
use openutau_phonemizers::g2p::{G2p, G2pDictionary};
use openutau_render::RenderPhrase;
use xxhash_rust::xxh64::xxh64;

use crate::cache::DiffSingerCache;
use crate::config::DsConfig;
use crate::speaker::SpeakerEmbedManager;
use crate::tensor::{self, NamedTensor, OnnxModel};
use crate::utils::{self, HEAD_FRAMES, TAIL_FRAMES};

pub struct LinguisticEncoder {
    pub root_path: PathBuf,
    pub config: DsConfig,
    /// "pitch" or "variance", for error messages.
    kind: &'static str,
    language_ids: HashMap<String, i64>,
    phoneme_tokens: IndexMap<String, i64>,
    linguistic_hash: u64,
    linguistic_model: OnnxModel,
    g2p: G2pDictionary,
    pub frame_ms: f32,
    speaker_embed_manager: OnceCell<SpeakerEmbedManager>,
}

/// The encoder outputs and the phone layout they were computed for.
pub struct Encoded {
    pub encoder_out: NamedTensor,
    pub x_masks: Option<NamedTensor>,
    pub ph_dur: Vec<i32>,
    pub total_frames: usize,
}

impl LinguisticEncoder {
    /// Loads `dsconfig.yaml` of `root_path`. `model_key` reads the model file name from the config
    /// ("pitch" or "variance").
    pub fn load(root_path: &Path, kind: &'static str, model_key: fn(&DsConfig) -> Option<&String>) -> anyhow::Result<(LinguisticEncoder, PathBuf)> {
        let config_path = root_path.join("dsconfig.yaml");
        let config = utils::read_utf8(&config_path)
            .and_then(|text| DsConfig::parse(&text))
            .with_context(|| format!("Failed to load {}", config_path.display()))?;
        let Some(model_file) = model_key(&config) else {
            bail!("This voicebank doesn't contain a {kind} model");
        };
        let model_path = root_path.join(model_file);
        let mut language_ids = HashMap::new();
        if config.use_lang_id {
            let Some(languages) = &config.languages else {
                bail!("\"languages\" field is not specified in dsconfig.yaml");
            };
            let path = root_path.join(languages);
            language_ids = utils::load_language_ids(&path).map_err(|e| {
                log::error!("failed to load language id from {}: {e:#}", path.display());
                e.context(format!("Failed to load {}", path.display()))
            })?;
        }
        let Some(phonemes) = &config.phonemes else {
            bail!("Configuration key \"phonemes\" is null.");
        };
        let phoneme_tokens = utils::load_phonemes(&root_path.join(phonemes))?;
        let Some(linguistic) = &config.linguistic else {
            bail!("Configuration key \"linguistic\" is null.");
        };
        let linguistic_path = root_path.join(linguistic);
        let linguistic_bytes = std::fs::read(&linguistic_path).with_context(|| format!("Could not find file '{}'.", linguistic_path.display()))?;
        let linguistic_hash = xxh64(&linguistic_bytes, 0);
        let linguistic_model = OnnxModel::from_memory(&linguistic_bytes, OnnxRunnerChoice::Default)?;
        let frame_ms = config.frame_ms();
        let g2p = load_g2p(root_path)?;
        let encoder = LinguisticEncoder {
            root_path: root_path.to_path_buf(),
            config,
            kind,
            language_ids,
            phoneme_tokens,
            linguistic_hash,
            linguistic_model,
            g2p,
            frame_ms,
            speaker_embed_manager: OnceCell::new(),
        };
        Ok((encoder, model_path))
    }

    pub fn is_vowel(&self, phoneme: &str) -> bool {
        self.g2p.is_vowel(phoneme)
    }

    pub fn speaker_embed_manager(&self) -> &SpeakerEmbedManager {
        self.speaker_embed_manager.get_or_init(|| SpeakerEmbedManager::new(&self.config, &self.root_path))
    }

    fn phoneme_tokenize(&self, phoneme: &str) -> anyhow::Result<i64> {
        self.phoneme_tokens.get(phoneme).copied().ok_or_else(|| {
            let phonemes = self.root_path.join(self.config.phonemes.as_deref().unwrap_or_default());
            anyhow!("Phoneme \"{phoneme}\" isn't supported by {} model. Please check {}", self.kind, phonemes.display())
        })
    }

    /// Fails for phonemes without a type in `dsdict.yaml`.
    pub fn check_symbols(&self, phrase: &RenderPhrase) -> anyhow::Result<()> {
        for phone in &phrase.phones {
            if !self.g2p.is_valid_symbol(&phone.phoneme) {
                bail!(
                    "Type definition of symbol \"{}\" not found. Consider adding it to dsdict.yaml of the {} predictor.",
                    phone.phoneme,
                    self.kind
                );
            }
        }
        Ok(())
    }

    /// Runs (or loads from the tensor cache) the linguistic encoder. `save_cache` is off for fast
    /// real-time pitch, which does not write cache files.
    pub fn encode(&self, phrase: &RenderPhrase, save_cache: bool) -> anyhow::Result<Encoded> {
        let frame_ms = self.frame_ms as f64;
        let segments = utils::padded_segments(phrase, frame_ms, HEAD_FRAMES, TAIL_FRAMES);
        let tokens = segments.iter().map(|s| self.phoneme_tokenize(&s.phoneme)).collect::<anyhow::Result<Vec<i64>>>()?;
        let ph_dur = utils::padded_phone_durations(phrase, frame_ms, HEAD_FRAMES, TAIL_FRAMES)?;
        let total_frames = ph_dur.iter().sum::<i32>() as usize;

        let mut inputs = vec![NamedTensor::int64_row("tokens", tokens)];
        if self.config.predict_dur {
            let (word_div, word_dur) =
                utils::padded_word_div_and_dur(phrase, &ph_dur, |p| self.g2p.is_vowel(p), frame_ms, HEAD_FRAMES, TAIL_FRAMES)?;
            inputs.push(NamedTensor::int64_row("word_div", word_div));
            inputs.push(NamedTensor::int64_row("word_dur", word_dur));
        } else {
            inputs.push(NamedTensor::int64_row("ph_dur", ph_dur.iter().map(|&d| d as i64).collect()));
        }
        if self.config.use_lang_id {
            let language_ids = utils::padded_language_ids(phrase, frame_ms, HEAD_FRAMES, TAIL_FRAMES, |phoneme| {
                self.language_ids.get(utils::phoneme_language(phoneme)).copied().unwrap_or(0)
            });
            inputs.push(NamedTensor::int64_row("languages", language_ids));
        }

        self.linguistic_model.verify_input_names(&inputs)?;
        let cache = preferences::get().diff_singer_tensor_cache.then(|| DiffSingerCache::new(self.linguistic_hash, &inputs));
        let cached = match &cache {
            Some(cache) => cache.load()?,
            None => None,
        };
        let outputs = match cached {
            Some(outputs) => outputs,
            None => {
                let outputs = self.linguistic_model.run(&inputs)?;
                if let (Some(cache), true) = (&cache, save_cache) {
                    cache.save(&outputs)?;
                    phrase.add_cache_file(Path::new(cache.filename()));
                }
                outputs
            }
        };
        let encoder_out = tensor::find(&outputs, "encoder_out")?.clone();
        let x_masks = outputs.iter().find(|t| t.name == "x_masks").cloned();
        Ok(Encoded { encoder_out, x_masks, ph_dur, total_frames })
    }
}

/// `dsdict.yaml` of the predictor folder; SP and AP are always vowels.
fn load_g2p(root_path: &Path) -> anyhow::Result<G2pDictionary> {
    let file = root_path.join("dsdict.yaml");
    if !file.is_file() {
        bail!("File not found: {}", file.display());
    }
    let load = || -> anyhow::Result<G2pDictionary> {
        let text = utils::read_utf8(&file)?;
        let mut builder = G2pDictionary::builder();
        builder.load(&text)?;
        builder.add_symbol("SP", true);
        builder.add_symbol("AP", true);
        Ok(builder.build())
    };
    load().with_context(|| format!("Failed to load {}", file.display()))
}
