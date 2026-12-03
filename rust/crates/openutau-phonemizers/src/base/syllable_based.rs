//! `SyllableBasedPhonemizer`: a base for VCV, VCCV, CVC and similar voicebank styles.
//!
//! "Vowel" means a stretchable phoneme and "consonant" a non-stretchable one. Phonemes are read from a
//! dictionary (YAML or CMUdict style) or the lyric, split into syllables `[V] [C..] [V]` and an ending,
//! turned into aliases by `process_syllable` / `process_ending`, then timed and pitch-mapped.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use indexmap::IndexMap;
use once_cell::sync::Lazy;
use openutau_core::api::{
    map_phoneme, Note, Phoneme, PhonemeAttributes, PhonemeExpression, Phonemizer, PhonemizerContext,
    PhonemizerResult,
};
use openutau_core::ustx::{abbr, SingerRef};
use parking_lot::Mutex;

use super::attr_at;
use crate::g2p::{G2pDictionary, G2pDictionaryBuilder, G2pFallbacks, G2pRef, G2pRemapper};
use crate::util::to_lower_invariant;
use crate::yaml_util;

const FORCED_ALIAS_SYMBOL: &str = "?";
const TRANSITION_BASIC_LENGTH_MS: f64 = 100.0;
const WORD_SEPARATORS: [char; 2] = [' ', '_'];
const NULL_PLACEHOLDER: &str = "null";

/// `[V] [C..] [V]`: the consonants before a vowel together with the previous vowel (for VC).
#[derive(Clone, Debug, Default)]
pub struct Syllable {
    /// Vowel of the previous syllable, empty at the start of a phrase.
    pub prev_v: String,
    pub cc: Vec<String>,
    /// The "base" phoneme; not necessarily a vowel when only consonants were given.
    pub v: String,
    /// Start of the vowel; VC and CC phonemes go before it.
    pub position: i32,
    /// Duration of the previous note, the container for VC and CC; -1 at the start.
    pub duration: i32,
    /// Tone for VC and CC.
    pub tone: i32,
    pub attr: Vec<PhonemeAttributes>,
    pub vowel_tone: i32,
    pub vowel_attr: Vec<PhonemeAttributes>,
    /// How many of `cc` come from the previous word.
    pub prev_word_consonants_count: usize,
    /// When true, a `None` phoneme extends the previous alias instead of making a break.
    pub can_alias_be_extended: bool,
    pub next_v: Option<String>,
    pub next_cc: Option<Vec<String>>,
    pub prev_base_phoneme: Option<String>,
    pub next_base_phoneme: Option<String>,
}

impl Syllable {
    pub fn next_vowel(&self) -> &str {
        self.next_v.as_deref().unwrap_or("")
    }
    pub fn next_cc(&self) -> &[String] {
        self.next_cc.as_deref().unwrap_or(&[])
    }
    pub fn prev_base_phoneme(&self) -> &str {
        self.prev_base_phoneme.as_deref().unwrap_or("")
    }
    pub fn next_base_phoneme(&self) -> &str {
        self.next_base_phoneme.as_deref().unwrap_or("")
    }
    pub fn is_starting_v(&self) -> bool {
        self.prev_v.is_empty() && self.cc.is_empty()
    }
    pub fn is_vv(&self) -> bool {
        !self.prev_v.is_empty() && self.cc.is_empty()
    }
    pub fn is_starting_cv(&self) -> bool {
        self.prev_v.is_empty() && !self.cc.is_empty()
    }
    pub fn is_vcv(&self) -> bool {
        !self.prev_v.is_empty() && !self.cc.is_empty()
    }
    pub fn is_starting_cv_with_one_consonant(&self) -> bool {
        self.prev_v.is_empty() && self.cc.len() == 1
    }
    pub fn is_vcv_with_one_consonant(&self) -> bool {
        !self.prev_v.is_empty() && self.cc.len() == 1
    }
    pub fn is_starting_cv_with_more_than_one_consonant(&self) -> bool {
        self.prev_v.is_empty() && self.cc.len() > 1
    }
    pub fn is_vcv_with_more_than_one_consonant(&self) -> bool {
        !self.prev_v.is_empty() && self.cc.len() > 1
    }
    pub fn previous_word_cc(&self) -> Vec<String> {
        self.cc.iter().take(self.prev_word_consonants_count).cloned().collect()
    }
    pub fn current_word_cc(&self) -> Vec<String> {
        self.cc.iter().skip(self.prev_word_consonants_count).cloned().collect()
    }
}

/// The consonants after the last vowel of a word.
#[derive(Clone, Debug, Default)]
pub struct Ending {
    pub prev_v: String,
    pub cc: Vec<String>,
    /// The tail lyric or symbol, e.g. `R`, `br`, `-`.
    pub tail: String,
    /// End of the last note; every ending phoneme lies before it.
    pub position: i32,
    /// Length of the last syllable, the container for VC, CC and C-.
    pub duration: i32,
    pub tone: i32,
    pub attr: Vec<PhonemeAttributes>,
}

impl Ending {
    pub fn has_tail(&self) -> bool {
        !self.tail.is_empty()
    }
    pub fn is_ending_v(&self) -> bool {
        self.cc.is_empty()
    }
    pub fn is_ending_vc(&self) -> bool {
        !self.cc.is_empty()
    }
    pub fn is_ending_vc_with_one_consonant(&self) -> bool {
        self.cc.len() == 1
    }
    pub fn is_ending_vc_with_more_than_one_consonant(&self) -> bool {
        self.cc.len() > 1
    }
}

/// A phoneme sequence rule from the YAML `replacements` / `fallbacks` lists.
#[derive(Clone, Debug, PartialEq)]
pub struct Replacement {
    pub from: Vec<String>,
    /// Whether `from` was a single scalar; scalar rules are splitting rules, lists are merging rules.
    pub from_is_scalar: bool,
    pub to: Vec<String>,
    /// `inside` (default), `boundary` or `all`.
    pub r#where: Option<String>,
}

impl Replacement {
    fn from_value(value: &serde_yaml::Value) -> Replacement {
        let from_value = yaml_util::get(value, "from");
        Replacement {
            from: from_value.map(yaml_util::string_list).unwrap_or_default(),
            from_is_scalar: from_value.is_some_and(|v| !v.is_sequence()),
            to: yaml_util::get(value, "to").map(yaml_util::string_list).unwrap_or_default(),
            r#where: match yaml_util::get(value, "where") {
                Some(w) => yaml_util::scalar(w),
                None => Some("inside".to_string()),
            },
        }
    }

    fn from_key(&self) -> String {
        self.from.join(",")
    }

    fn applies(&self, is_boundary: bool) -> bool {
        match self.r#where.as_deref() {
            Some("all") => true,
            Some("inside") => !is_boundary,
            Some("boundary") => is_boundary,
            _ => false,
        }
    }
}

/// `SyllableBasedPhonemizer.YAMLData`.
#[derive(Clone, Debug, Default)]
struct YamlData {
    isglides: Option<bool>,
    symbols: Vec<(String, String)>,
    replacements: Vec<Replacement>,
    fallbacks: Vec<Replacement>,
    timings: Vec<(Option<String>, f64)>,
    diphthongs: Vec<(Option<String>, Option<String>)>,
    vowelsustains: Vec<(Option<String>, Option<String>, f64)>,
}

impl YamlData {
    fn parse(text: &str) -> anyhow::Result<YamlData> {
        let doc = yaml_util::parse(text)?;
        Ok(YamlData {
            isglides: yaml_util::get_bool(&doc, "isglides"),
            symbols: yaml_util::get_seq(&doc, "symbols")
                .iter()
                .filter_map(|s| Some((yaml_util::get_str(s, "symbol")?, yaml_util::get_str(s, "type")?)))
                .collect(),
            replacements: yaml_util::get_seq(&doc, "replacements").iter().map(Replacement::from_value).collect(),
            fallbacks: yaml_util::get_seq(&doc, "fallbacks").iter().map(Replacement::from_value).collect(),
            timings: yaml_util::get_seq(&doc, "timings")
                .iter()
                .map(|t| (yaml_util::get_str(t, "symbol"), yaml_util::get_f64(t, "value").unwrap_or(0.0)))
                .collect(),
            diphthongs: yaml_util::get_seq(&doc, "diphthongs")
                .iter()
                .map(|d| (yaml_util::get_str(d, "from"), yaml_util::get_str(d, "to")))
                .collect(),
            vowelsustains: yaml_util::get_seq(&doc, "vowelsustains")
                .iter()
                .map(|v| {
                    (
                        yaml_util::get_str(v, "symbol"),
                        yaml_util::get_str(v, "sustain"),
                        yaml_util::get_f64(v, "offset").unwrap_or(0.0),
                    )
                })
                .collect(),
        })
    }
}

type YamlCache = HashMap<PathBuf, (Option<SystemTime>, Option<Arc<YamlData>>)>;
static YAML_CACHE: Lazy<Mutex<YamlCache>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn load_yaml_cached(path: &Path) -> Option<Arc<YamlData>> {
    let full_path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let last_write = std::fs::metadata(&full_path).and_then(|m| m.modified()).ok();
    if let Some((cached_time, data)) = YAML_CACHE.lock().get(&full_path) {
        if *cached_time == last_write {
            return data.clone();
        }
    }
    let parsed = match std::fs::read(&full_path).map_err(anyhow::Error::from).and_then(|bytes| {
        YamlData::parse(&String::from_utf8_lossy(&bytes))
    }) {
        Ok(data) => Some(Arc::new(data)),
        Err(e) => {
            log::error!("Failed to deserialize YAML at '{}': {e:#}", full_path.display());
            return None;
        }
    };
    YAML_CACHE.lock().insert(full_path, (last_write, parsed.clone()));
    parsed
}

fn distinct_concat(first: Vec<String>, second: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    first.into_iter().chain(second.iter().cloned()).filter(|s| seen.insert(s.clone())).collect()
}

/// State of the C# base class. Concrete phonemizers set `vowels`, `consonants` and
/// `dictionary_replacements` in their constructor, as the C# constructors do.
pub struct SyllableBasedState {
    pub singer: Option<SingerRef>,
    pub ctx: PhonemizerContext,
    singer_loaded: bool,
    needs_load: bool,
    dictionary: Option<G2pRef>,
    error: String,
    /// Aliases flagged as glides during the current `process` call.
    pub runtime_glides: HashSet<String>,
    pub enable_glides: bool,

    pub vowels: Vec<String>,
    pub consonants: Vec<String>,
    pub tails: Vec<String>,
    pub affricate: Vec<String>,
    pub fricative: Vec<String>,
    pub aspirate: Vec<String>,
    pub semivowel: Vec<String>,
    pub liquid: Vec<String>,
    pub nasal: Vec<String>,
    pub stop: Vec<String>,
    pub tap: Vec<String>,

    pub dictionary_replacements: HashMap<String, String>,
    /// YAML `timings`, in file order: overrides that match by substring are tried longest first.
    pub phoneme_overrides: IndexMap<String, f64>,
    pub yaml_fallbacks: Vec<Replacement>,
    pub cons_exceptions: Vec<String>,
    pub diphthong_tails: HashMap<String, String>,
    pub diphthong_splits: HashMap<String, Vec<String>>,
    pub vowel_sustains: HashMap<String, (String, f64)>,
    pub merging_replacements: Vec<Replacement>,
    pub splitting_replacements: Vec<Replacement>,

    backup_vowels: Option<Vec<String>>,
    backup_consonants: Option<Vec<String>>,
    backup_diphthong_tails: Option<HashMap<String, String>>,
    backup_diphthong_splits: Option<HashMap<String, Vec<String>>>,
    backup_dictionary_replacements: Option<HashMap<String, String>>,
    backup_vowel_sustains: Option<HashMap<String, (String, f64)>>,
}

impl Default for SyllableBasedState {
    fn default() -> Self {
        SyllableBasedState {
            singer: None,
            ctx: PhonemizerContext::default(),
            singer_loaded: false,
            needs_load: false,
            dictionary: None,
            error: String::new(),
            runtime_glides: HashSet::new(),
            enable_glides: true,
            vowels: Vec::new(),
            consonants: Vec::new(),
            tails: vec!["-".to_string(), "R".to_string()],
            affricate: Vec::new(),
            fricative: Vec::new(),
            aspirate: Vec::new(),
            semivowel: Vec::new(),
            liquid: Vec::new(),
            nasal: Vec::new(),
            stop: Vec::new(),
            tap: Vec::new(),
            dictionary_replacements: HashMap::new(),
            phoneme_overrides: IndexMap::new(),
            yaml_fallbacks: Vec::new(),
            cons_exceptions: Vec::new(),
            diphthong_tails: HashMap::new(),
            diphthong_splits: HashMap::new(),
            vowel_sustains: HashMap::new(),
            merging_replacements: Vec::new(),
            splitting_replacements: Vec::new(),
            backup_vowels: None,
            backup_consonants: None,
            backup_diphthong_tails: None,
            backup_diphthong_splits: None,
            backup_dictionary_replacements: None,
            backup_vowel_sustains: None,
        }
    }
}

impl SyllableBasedState {
    pub fn has_dictionary(&self) -> bool {
        self.dictionary.is_some()
    }

    pub fn dictionary(&self) -> Option<&G2pRef> {
        self.dictionary.as_ref()
    }

    pub fn set_error(&mut self, error: impl Into<String>) {
        self.error = error.into();
    }

    pub fn tick_to_ms(&self, tick: i32) -> f64 {
        self.ctx.tick_to_ms(tick)
    }

    pub fn ms_to_tick(&self, ms: f64) -> i32 {
        self.ctx.ms_to_tick(ms)
    }

    pub fn bpm(&self) -> f64 {
        self.ctx.bpm()
    }
}

fn contains(list: &[String], item: &str) -> bool {
    list.iter().any(|s| s == item)
}

#[derive(Clone, Debug, Default)]
struct RawPhoneme {
    phoneme: Option<String>,
    position: i32,
    expressions: Vec<PhonemeExpression>,
}

/// The virtual and protected members of the C# base class. Override a hook by implementing it;
/// call the `default_*` function of the same name to reach the base implementation.
pub trait SyllableBased: Send + 'static {
    fn base(&self) -> &SyllableBasedState;
    fn base_mut(&mut self) -> &mut SyllableBasedState;

    /// `GetVowels`; the live list that YAML symbols extend.
    fn get_vowels(&self) -> Vec<String> {
        self.base().vowels.clone()
    }

    /// `GetConsonants`; only needed with a dictionary.
    fn get_consonants(&self) -> Vec<String> {
        self.base().consonants.clone()
    }

    /// Aliases for a syllable, like VCV, or VC + CV, or -CV. `None` extends the previous alias.
    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>>;

    /// Aliases for an ending, like V-, VC-, or VC+C.
    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>>;

    /// Simple alias to alias fallbacks.
    fn get_aliases_fallback(&self) -> Option<&HashMap<String, String>> {
        None
    }

    fn init(&mut self) {}

    /// A dictionary file in the dictionaries folder; phonetic input is used when it is missing.
    fn get_dictionary_name(&self) -> Option<String> {
        None
    }

    fn tokenize_phonemes(&self, raw: &str) -> Vec<String> {
        default_tokenize_phonemes(self, raw)
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        default_get_symbols(self, note)
    }

    /// Whether a consonant is placed on the note instead of before it.
    fn is_glide(&self, alias: &str) -> bool {
        self.base().runtime_glides.contains(alias) && self.base().enable_glides
    }

    fn no_gap(&self) -> bool {
        true
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.base().dictionary_replacements.clone()
    }

    fn make_syllables(
        &mut self,
        notes: &[Note],
        prev_ending: Option<Ending>,
        next_ending: Option<Ending>,
    ) -> Option<Vec<Syllable>> {
        default_make_syllables(self, notes, prev_ending, next_ending)
    }

    /// Splits the last note when there are more syllables than notes.
    fn handle_not_enough_notes(&self, notes: &[Note], vowel_ids: &[usize]) -> Vec<Note> {
        default_handle_not_enough_notes(notes, vowel_ids)
    }

    fn handle_word_not_found(&mut self, note: &Note) -> Option<Vec<String>> {
        default_handle_word_not_found(self, note)
    }

    fn get_dictionary_word_phonemes(&self, phonemes: &str) -> Vec<String> {
        phonemes.split(' ').map(String::from).collect()
    }

    fn replace_phoneme(&self, phoneme: &str, _tone: i32) -> String {
        if phoneme.is_empty() {
            return String::new();
        }
        self.base().dictionary_replacements.get(phoneme).cloned().unwrap_or_else(|| phoneme.to_string())
    }

    /// Contextual fallbacks of a concrete phonemizer. Tokens in `suppressed` must stay untouched.
    fn get_hardcoded_fallback(&self, _alias: &str, _tone: i32, _suppressed: &HashSet<String>) -> Option<String> {
        None
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        default_validate_alias(self, alias, tone)
    }

    /// Transition length before tempo and note length scaling.
    fn get_transition_basic_length_ms(&self, _alias: &str) -> f64 {
        self.get_transition_basic_length_ms_by_constant()
    }

    fn get_transition_multiplier(&self, alias: &str) -> f64 {
        self.base().phoneme_overrides.get(alias).copied().unwrap_or(1.0)
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, _tone: i32, _attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms(alias)
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        Vec::new()
    }

    fn load_base_dictionary(&self) -> G2pRef {
        default_load_base_dictionary(self)
    }

    /// CMUdict style: words and phonemes separated by two spaces, phonemes by one.
    fn parse_dictionary(&self, text: &str, builder: &mut G2pDictionaryBuilder) {
        default_parse_dictionary(self, text, builder)
    }

    fn sync_attributes(&self, notes: &[Note], symbols: &[Option<String>], start: usize, attrs: &mut Vec<PhonemeAttributes>) {
        default_sync_attributes(self, notes, symbols, start, attrs)
    }

    fn get_dynamic_phoneme_attributes(
        &self,
        _alias: &str,
        _index: i32,
        current: PhonemeAttributes,
        _notes: &[Note],
    ) -> PhonemeAttributes {
        current
    }

    /// When true, lyrics and hints are greedily split into known symbols instead of on spaces.
    fn enable_phoneme_tokenization(&self) -> bool {
        false
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        None
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        None
    }

    fn yaml_version(&self) -> Option<&'static str> {
        None
    }

    fn is_group_keyword(&self, rule: &str) -> bool {
        default_is_group_keyword(rule)
    }

    fn is_group_match(&self, rule: &str, actual: &str) -> bool {
        default_is_group_match(self, rule, actual)
    }

    fn apply_replacements(&self, input: Vec<String>, is_boundary: bool) -> Vec<String> {
        default_apply_replacements(self, input, is_boundary)
    }

    fn assign_all_affixes(&self, phonemes: Vec<Phoneme>, notes: &[Note], prevs: &[Note], attrs: &[PhonemeAttributes]) -> Vec<Phoneme> {
        default_assign_all_affixes(self, phonemes, notes, prevs, attrs)
    }

    // Helpers that the C# base does not let subclasses override.

    fn glides(&mut self, alias: &str) {
        self.base_mut().runtime_glides.insert(alias.to_string());
    }

    fn singer(&self) -> Option<&SingerRef> {
        self.base().singer.as_ref()
    }

    fn tick_to_ms(&self, tick: i32) -> f64 {
        self.base().tick_to_ms(tick)
    }

    fn ms_to_tick(&self, ms: f64) -> i32 {
        self.base().ms_to_tick(ms)
    }

    /// Whether an alias exists, mapped or not.
    fn has_oto(&self, alias: &str, tone: i32) -> bool {
        let Some(singer) = self.base().singer.as_ref() else {
            return false;
        };
        if !singer.loaded() || alias.is_empty() {
            return false;
        }
        singer.try_get_mapped_oto(alias, tone, None).is_some()
            || singer.try_get_oto(alias).is_some()
            || singer.try_get_mapped_oto(alias, tone, Some("")).is_some()
    }

    /// Adds the first existing alias of `targets`; true if one was added.
    fn try_add_phoneme<S: AsRef<str>>(&self, phonemes: &mut Vec<Option<String>>, tone: i32, targets: &[S]) -> bool
    where
        Self: Sized,
    {
        match targets.iter().map(AsRef::as_ref).find(|t| self.has_oto(t, tone)) {
            Some(target) => {
                phonemes.push(Some(target.to_string()));
                true
            }
            None => false,
        }
    }

    /// `TryAddPhoneme(source, tone, isGlide, targets)`: also flags the added alias as a glide.
    fn try_add_glide_phoneme<S: AsRef<str>>(
        &mut self,
        phonemes: &mut Vec<Option<String>>,
        tone: i32,
        is_glide: bool,
        targets: &[S],
    ) -> bool
    where
        Self: Sized,
    {
        let Some(target) = targets.iter().map(AsRef::as_ref).find(|t| self.has_oto(t, tone)).map(String::from) else {
            return false;
        };
        if is_glide {
            self.glides(&target);
        }
        phonemes.push(Some(target));
        true
    }

    fn can_make_alias_extension(&self, syllable: &Syllable) -> bool {
        syllable.can_alias_be_extended && syllable.prev_v == syllable.v && syllable.cc.is_empty()
    }

    fn are_tones_from_the_same_subbank(&self, tone1: i32, tone2: i32) -> bool {
        let Some(singer) = self.base().singer.as_ref() else {
            return true;
        };
        let subbanks = singer.subbanks();
        if subbanks.len() == 1 || tone1 == tone2 {
            return true;
        }
        for subbank in &subbanks {
            let has1 = subbank.tone_set.contains(&tone1);
            let has2 = subbank.tone_set.contains(&tone2);
            if has1 && has2 {
                return true;
            }
            if has1 != has2 {
                return false;
            }
        }
        true
    }

    fn is_short_syllable(&self, syllable: &Syllable) -> bool {
        syllable.duration != -1 && self.tick_to_ms(syllable.duration) < self.get_transition_basic_length_ms("") * 2.0
    }

    fn is_short_ending(&self, ending: &Ending) -> bool {
        self.tick_to_ms(ending.duration) < self.get_transition_basic_length_ms("") * 2.0
    }

    fn get_transition_basic_length_ms_by_constant(&self) -> f64 {
        TRANSITION_BASIC_LENGTH_MS * self.get_tempo_note_length_factor()
    }

    /// Preutterance (plus negative overlap) of the mapped alias.
    fn get_transition_basic_length_ms_by_oto(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        let Some(singer) = self.base().singer.as_ref().filter(|_| !alias.is_empty()) else {
            return self.get_transition_basic_length_ms_by_constant();
        };
        let color = attr.voice_color.clone().unwrap_or_default();
        let alt = attr.alternate.map(|a| a.to_string()).unwrap_or_default();
        let tone = tone + attr.tone_shift.unwrap_or(0);
        let validated = self.validate_alias(alias, tone);
        let mut mapped = map_phoneme(&validated, tone, &color, &alt, singer);
        if !alt.is_empty() && alt != "0" && mapped == validated {
            if let Some(oto) = singer.try_get_mapped_oto(&format!("{validated}{alt}"), tone, Some(&color)) {
                mapped = oto.alias.clone();
            }
        }
        match singer.try_get_mapped_oto(&mapped, tone, None) {
            Some(oto) if oto.overlap < 0.0 => oto.preutter - oto.overlap,
            Some(oto) => oto.preutter,
            None => self.get_transition_basic_length_ms_by_constant(),
        }
    }

    /// From 1 down to 0.33, shortening transitions at high tempo.
    fn get_tempo_note_length_factor(&self) -> f64 {
        (300.0 - self.base().bpm().clamp(90.0, 300.0)) / (300.0 - 90.0) / 3.0 + 0.33
    }

    /// Whether a note extends the previous syllable's vowel.
    fn is_syllable_vowel_extension_note(&self, note: &Note) -> bool {
        note.lyric.starts_with("+~") || note.lyric.starts_with("+*")
    }

    fn make_ending(&mut self, notes: &[Note]) -> Option<Ending>
    where
        Self: Sized,
    {
        if notes.is_empty() || notes[0].lyric.starts_with(FORCED_ALIAS_SYMBOL) {
            return None;
        }
        let (symbols, vowel_ids, notes) = get_symbols_and_vowels(self, notes)?;
        let last_vowel = *vowel_ids.last()?;
        Some(Ending {
            prev_v: symbols[last_vowel].clone(),
            cc: symbols[last_vowel + 1..].to_vec(),
            tail: String::new(),
            tone: notes.last()?.tone,
            attr: notes.last()?.phoneme_attributes.clone(),
            duration: notes.iter().skip(vowel_ids.len() - 1).map(|n| n.duration).sum(),
            position: notes.iter().map(|n| n.duration).sum(),
        })
    }
}

pub fn default_tokenize_phonemes<T: SyllableBased + ?Sized>(this: &T, raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    if raw.is_empty() {
        return tokens;
    }
    let known_consonants =
        if this.base().consonants.is_empty() { this.get_consonants() } else { this.base().consonants.clone() };
    let mut seen = HashSet::new();
    let mut all_known: Vec<String> = this
        .get_vowels()
        .into_iter()
        .chain(known_consonants)
        .chain(this.base().tails.iter().cloned())
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect();
    all_known.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
    let mut rest = raw;
    while let Some(first) = rest.chars().next() {
        match all_known.iter().find(|symbol| rest.starts_with(symbol.as_str())) {
            Some(symbol) => {
                tokens.push(symbol.clone());
                rest = &rest[symbol.len()..];
            }
            None => {
                tokens.push(first.to_string());
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    tokens
}

pub fn default_get_symbols<T: SyllableBased + ?Sized>(this: &mut T, note: &Note) -> Option<Vec<String>> {
    let raw_symbols = |this: &T, lyrics: &str| -> Vec<String> {
        if lyrics.is_empty() {
            return Vec::new();
        }
        let parts = lyrics.split(' ').filter(|s| !s.is_empty());
        if !this.enable_phoneme_tokenization() {
            return parts.map(String::from).collect();
        }
        if lyrics.contains(' ') {
            return parts.flat_map(|part| this.tokenize_phonemes(part)).collect();
        }
        this.tokenize_phonemes(lyrics)
    };

    if contains(&this.base().tails, &note.lyric) {
        return Some(vec![note.lyric.clone()]);
    }
    let Some(dictionary) = this.base().dictionary.clone() else {
        return Some(raw_symbols(this, &note.lyric));
    };
    if let Some(hint) = note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
        return Some(raw_symbols(this, hint));
    }
    let mut result = Vec::new();
    for subword in note.lyric.trim().split(WORD_SEPARATORS).filter(|s| !s.is_empty()) {
        match dictionary.query(subword).or_else(|| dictionary.query(&to_lower_invariant(subword))) {
            Some(mut phonemes) => {
                for phoneme in &mut phonemes {
                    if let Some(replaced) = this.base().dictionary_replacements.get(phoneme.as_str()) {
                        *phoneme = replaced.clone();
                    }
                }
                result.extend(phonemes);
            }
            None => result.extend(this.handle_word_not_found(note)?),
        }
    }
    Some(result)
}

pub fn default_make_syllables<T: SyllableBased + ?Sized>(
    this: &mut T,
    input_notes: &[Note],
    prev_ending: Option<Ending>,
    next_ending: Option<Ending>,
) -> Option<Vec<Syllable>> {
    let (symbols, vowel_ids, notes) = get_symbols_and_vowels(this, input_notes)?;
    let first_vowel_id = vowel_ids[0];
    if notes.len() < vowel_ids.len() {
        this.base_mut().error = format!("Not enough extension notes, {} more expected", vowel_ids.len() - notes.len());
        return None;
    }

    let mut syllables = vec![Syllable::default(); vowel_ids.len()];
    syllables[0] = match &prev_ending {
        Some(prev) => {
            let mut beginning_cc = prev.cc.clone();
            beginning_cc.extend(symbols[..first_vowel_id].iter().cloned());
            Syllable {
                prev_v: prev.prev_v.clone(),
                cc: beginning_cc,
                v: symbols[first_vowel_id].clone(),
                tone: prev.tone,
                attr: prev.attr.clone(),
                duration: prev.duration,
                position: 0,
                vowel_tone: notes[0].tone,
                vowel_attr: notes[0].phoneme_attributes.clone(),
                prev_word_consonants_count: prev.cc.len(),
                ..Default::default()
            }
        }
        None => Syllable {
            prev_v: String::new(),
            cc: symbols[..first_vowel_id].to_vec(),
            v: symbols[first_vowel_id].clone(),
            tone: notes[0].tone,
            attr: notes[0].phoneme_attributes.clone(),
            duration: -1,
            position: 0,
            vowel_tone: notes[0].tone,
            vowel_attr: notes[0].phoneme_attributes.clone(),
            ..Default::default()
        },
    };

    let mut note_i = 1;
    let mut ccs = Vec::new();
    let mut position = 0;
    let mut symbol_i = first_vowel_id + 1;
    while symbol_i < symbols.len() && note_i < notes.len() {
        if !vowel_ids.contains(&symbol_i) {
            ccs.push(symbols[symbol_i].clone());
        } else {
            position += notes[note_i - 1].duration;
            syllables[note_i] = Syllable {
                prev_v: syllables[note_i - 1].v.clone(),
                cc: std::mem::take(&mut ccs),
                v: symbols[symbol_i].clone(),
                tone: notes[note_i - 1].tone,
                attr: notes[note_i - 1].phoneme_attributes.clone(),
                duration: notes[note_i - 1].duration,
                position,
                vowel_tone: notes[note_i].tone,
                vowel_attr: notes[note_i].phoneme_attributes.clone(),
                can_alias_be_extended: true,
                ..Default::default()
            };
            note_i += 1;
        }
        symbol_i += 1;
    }

    for i in 0..syllables.len() {
        let (next_v, next_cc) = if i + 1 < syllables.len() {
            (syllables[i + 1].v.clone(), syllables[i + 1].cc.clone())
        } else if let Some(next) = &next_ending {
            (next.prev_v.clone(), next.cc.clone())
        } else {
            (String::new(), Vec::new())
        };
        syllables[i].next_v = Some(next_v);
        syllables[i].next_cc = Some(next_cc);
    }
    Some(syllables)
}

pub fn default_handle_not_enough_notes(notes: &[Note], vowel_ids: &[usize]) -> Vec<Note> {
    let mut new_notes: Vec<Note> = notes[..notes.len() - 1].to_vec();
    let last_note = &notes[notes.len() - 1];
    let mut position = last_note.position;
    let notes_to_split = (vowel_ids.len() - new_notes.len()) as i32;
    let duration = last_note.duration / notes_to_split / 15 * 15;
    for i in 0..notes_to_split {
        let duration_final =
            if i != notes_to_split - 1 { duration } else { last_note.duration - duration * (notes_to_split - 1) };
        new_notes.push(Note {
            position,
            duration: duration_final,
            tone: last_note.tone,
            phoneme_attributes: last_note.phoneme_attributes.clone(),
            ..Default::default()
        });
        position += duration_final;
    }
    new_notes
}

pub fn default_handle_word_not_found<T: SyllableBased + ?Sized>(this: &mut T, note: &Note) -> Option<Vec<String>> {
    let attr = attr_at(note, 0);
    let ctx = &this.base().ctx;
    let alt = attr.alternate.or_else(|| ctx.parent_alternate()).map(|a| a.to_string()).unwrap_or_default();
    let color = attr.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
    let tone_shift = attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
    let mapped = match this.base().singer.as_ref() {
        Some(singer) => map_phoneme(&note.lyric, note.tone + tone_shift, &color, &alt, singer),
        None => note.lyric.clone(),
    };
    this.base_mut().error = if this.has_oto(&mapped, note.tone) { mapped } else { "word not found".to_string() };
    None
}

/// Applies YAML fallbacks first; a `{from: x, to: x}` rule suppresses every other fallback for `x`.
pub fn default_validate_alias<T: SyllableBased + ?Sized>(this: &T, alias: &str, tone: i32) -> String {
    if alias.is_empty() || !super::is_loaded(&this.base().singer) || this.has_oto(alias, tone) {
        return alias.to_string();
    }

    let mut single_rules: Vec<&Replacement> = this.base().yaml_fallbacks.iter().filter(|r| r.from.len() == 1).collect();
    single_rules.sort_by_key(|r| std::cmp::Reverse(r.from[0].chars().count()));
    let token = |r: &Replacement| r.from[0].trim_matches(|c| c == '(' || c == ')').to_string();

    let mut suppressed = HashSet::new();
    let mut has_custom_override = false;
    for rule in &single_rules {
        let from = token(rule);
        if alias.contains(from.as_str()) {
            if rule.to.len() == 1 && rule.to[0] == from {
                suppressed.insert(from);
            } else if !rule.to.is_empty() {
                has_custom_override = true;
            }
        }
    }

    for rule in &single_rules {
        let from = token(rule);
        if suppressed.contains(&from) || !alias.contains(from.as_str()) {
            continue;
        }
        for target in &rule.to {
            let candidate = alias.replace(from.as_str(), target);
            if this.has_oto(&candidate, tone) {
                return candidate;
            }
        }
    }

    let mut cascaded = alias.to_string();
    let mut changed = false;
    for rule in &single_rules {
        let from = token(rule);
        if suppressed.contains(&from) || !cascaded.contains(from.as_str()) {
            continue;
        }
        for target in &rule.to {
            let candidate = cascaded.replace(from.as_str(), target);
            if this.has_oto(&candidate, tone) {
                return candidate;
            }
        }
        if let Some(first) = rule.to.first() {
            cascaded = cascaded.replace(from.as_str(), first);
            changed = true;
        }
    }
    if changed && this.has_oto(&cascaded, tone) {
        return cascaded;
    }

    let alias_is_suppressed = suppressed.iter().any(|t| alias.contains(t.as_str()));
    if !suppressed.is_empty() && !has_custom_override && alias_is_suppressed {
        return alias.to_string();
    }

    if let Some(fallback) = this.get_hardcoded_fallback(alias, tone, &suppressed) {
        if !fallback.is_empty() && fallback != alias && this.has_oto(&fallback, tone) {
            return fallback;
        }
    }

    if let Some(target) = this.get_aliases_fallback().and_then(|f| f.get(alias)) {
        if !alias_is_suppressed && this.has_oto(target, tone) {
            return target.clone();
        }
    }

    if changed {
        cascaded
    } else {
        alias.to_string()
    }
}

pub fn default_load_base_dictionary<T: SyllableBased + ?Sized>(this: &T) -> G2pRef {
    let mut g2ps: Vec<G2pRef> = Vec::new();
    let base = this.base();
    let singer = base.singer.as_ref().filter(|s| s.found() && s.loaded());

    if let Some(file_name) = this.yaml_file_name() {
        let plugin_dir = &base.ctx.plugin_dir;
        let path = (!plugin_dir.as_os_str().is_empty()).then(|| plugin_dir.join(file_name));
        if let (Some(path), Some(template)) = (&path, this.yaml_template()) {
            if !path.exists() {
                let _ = std::fs::create_dir_all(plugin_dir);
                if let Err(e) = std::fs::write(path, template) {
                    log::error!("Failed to write {}: {e}", path.display());
                }
            }
        }
        if let Some(singer) = singer {
            let file = Path::new(&singer.location()).join(file_name);
            if file.exists() {
                match load_dictionary_file(&file) {
                    Ok(dict) => g2ps.push(Arc::new(dict)),
                    Err(e) => log::error!("Failed to load {}: {e:#}", file.display()),
                }
            }
        }
        if let Some(path) = path.filter(|p| p.exists()) {
            match load_dictionary_file(&path) {
                Ok(dict) => g2ps.push(Arc::new(dict)),
                Err(e) => log::error!("Failed to load {}: {e:#}", path.display()),
            }
        }
    } else if let Some(name) = this.get_dictionary_name().filter(|n| !n.is_empty()) {
        let file = base.ctx.dictionaries_path.join(&name);
        if file.is_file() {
            if let Ok(bytes) = std::fs::read(&file) {
                let text = String::from_utf8_lossy(&bytes);
                let mut builder = G2pDictionary::builder();
                for vowel in this.get_vowels() {
                    builder.add_symbol(&vowel, true);
                }
                for consonant in this.get_consonants() {
                    builder.add_symbol(&consonant, false);
                }
                builder.add_entry("a", ["a"]);
                this.parse_dictionary(&text, &mut builder);
                g2ps.push(Arc::new(builder.build()));
            }
        }
    }

    g2ps.extend(this.get_base_g2ps());
    Arc::new(G2pFallbacks::new(g2ps))
}

fn load_dictionary_file(path: &Path) -> anyhow::Result<G2pDictionary> {
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let mut builder = G2pDictionary::builder();
    builder.load(&text)?;
    Ok(builder.build())
}

pub fn default_parse_dictionary<T: SyllableBased + ?Sized>(this: &T, text: &str, builder: &mut G2pDictionaryBuilder) {
    let replacements = this.get_dictionary_phonemes_replacement();
    for line in text.split(['\n']).map(|l| l.strip_suffix('\r').unwrap_or(l)).filter(|l| !l.is_empty()) {
        if line.starts_with(";;;") {
            continue;
        }
        let parts: Vec<&str> = line.trim().split("  ").collect();
        if parts.len() != 2 {
            continue;
        }
        let values: Vec<String> = this
            .get_dictionary_word_phonemes(parts[1])
            .into_iter()
            .map(|n| replacements.get(&n).cloned().unwrap_or(n))
            .collect();
        builder.add_entry(parts[0], values);
    }
}

pub fn default_sync_attributes<T: SyllableBased + ?Sized>(
    this: &T,
    notes: &[Note],
    symbols: &[Option<String>],
    start: usize,
    attrs: &mut Vec<PhonemeAttributes>,
) {
    for (i, symbol) in symbols.iter().enumerate() {
        let global_index = (start + i) as i32;
        let existing = attrs.iter().position(|a| a.index == global_index);
        let attr = existing
            .map(|e| attrs[e].clone())
            .unwrap_or_else(|| PhonemeAttributes { index: global_index, ..Default::default() });
        let attr = this.get_dynamic_phoneme_attributes(symbol.as_deref().unwrap_or(""), global_index, attr, notes);
        match existing {
            Some(e) => attrs[e] = attr,
            None => attrs.push(attr),
        }
    }
}

const GROUP_KEYWORDS: [&str; 12] = [
    "vowel", "vowels", "consonant", "consonants", "affricate", "fricative", "aspirate", "semivowel", "liquid", "nasal",
    "stop", "tap",
];

fn trim_parens(s: &str) -> &str {
    s.trim_matches(|c| c == '(' || c == ')')
}

fn base_group_of(rule: &str) -> &str {
    rule.split(['!', '=', '&']).next().unwrap_or("")
}

pub fn default_is_group_keyword(rule: &str) -> bool {
    if rule.is_empty() {
        return false;
    }
    GROUP_KEYWORDS.contains(&to_lower_invariant(base_group_of(trim_parens(rule))).as_str())
}

/// Group rules: `vowel`, `nasal!m,n` (exclusions), `stop=p,t` (restrictions), `liquid&w,y` (additions).
pub fn default_is_group_match<T: SyllableBased + ?Sized>(this: &T, rule: &str, actual: &str) -> bool {
    if rule.is_empty() || actual.is_empty() {
        return false;
    }
    let clean = trim_parens(rule);
    let base_group = to_lower_invariant(base_group_of(clean));

    if let Some(i) = clean.find('&') {
        let added = clean[i + 1..].split(['!', '=']).next().unwrap_or("");
        for inc in added.split(',').map(str::trim) {
            let matched = if this.is_group_keyword(inc) { this.is_group_match(inc, actual) } else { inc == actual };
            if matched {
                return true;
            }
        }
    }

    let base = this.base();
    let in_base_group = match base_group.as_str() {
        "vowel" | "vowels" => contains(&this.get_vowels(), actual),
        "consonant" | "consonants" => {
            if base.consonants.is_empty() {
                contains(&this.get_consonants(), actual)
            } else {
                contains(&base.consonants, actual)
            }
        }
        "affricate" => contains(&base.affricate, actual),
        "fricative" => contains(&base.fricative, actual),
        "aspirate" => contains(&base.aspirate, actual),
        "semivowel" => contains(&base.semivowel, actual),
        "liquid" => contains(&base.liquid, actual),
        "nasal" => contains(&base.nasal, actual),
        "stop" => contains(&base.stop, actual),
        "tap" => contains(&base.tap, actual),
        _ => false,
    };
    if !in_base_group {
        return false;
    }
    if let Some(i) = clean.find('!') {
        let excluded = clean[i + 1..].split(['=', '&']).next().unwrap_or("");
        if excluded.split(',').map(str::trim).any(|s| s == actual) {
            return false;
        }
    }
    if let Some(i) = clean.find('=') {
        let restricted = clean[i + 1..].split(['!', '&']).next().unwrap_or("");
        if !restricted.split(',').map(str::trim).any(|s| s == actual) {
            return false;
        }
    }
    true
}

/// Builds the replacement output of one `to` entry: `+` concatenates, and the first group keyword
/// part is replaced by a captured phoneme.
fn build_target<T: SyllableBased + ?Sized>(this: &T, to: &str, capture: impl FnOnce(&str) -> Option<String>) -> String {
    let parts: Vec<&str> = to.split('+').collect();
    let mut clean_parts = Vec::with_capacity(parts.len());
    let mut base_group_to: Option<String> = None;
    for part in parts {
        let no_parens = trim_parens(part);
        let potential_group = match no_parens.find(['!', '=', '&']) {
            Some(cutoff) => &no_parens[..cutoff],
            None => no_parens,
        };
        if base_group_to.is_none() && this.is_group_keyword(potential_group) {
            base_group_to = Some(potential_group.to_string());
            clean_parts.push(potential_group.to_string());
        } else {
            clean_parts.push(no_parens.to_string());
        }
    }
    let replacement = base_group_to.as_deref().and_then(|g| capture(g).map(|c| (g.to_string(), c)));
    match replacement {
        Some((group, captured)) => {
            clean_parts.iter().map(|p| if *p == group { captured.as_str() } else { p.as_str() }).collect()
        }
        None => clean_parts.concat(),
    }
}

pub fn default_apply_replacements<T: SyllableBased + ?Sized>(this: &T, input: Vec<String>, is_boundary: bool) -> Vec<String> {
    let base = this.base();
    if base.merging_replacements.is_empty() && base.splitting_replacements.is_empty() {
        return input;
    }
    let total_len = |r: &Replacement| r.from.iter().map(|s| s.chars().count()).sum::<usize>();
    let mut valid_rules: Vec<&Replacement> = base
        .merging_replacements
        .iter()
        .chain(base.splitting_replacements.iter())
        .filter(|r| r.applies(is_boundary))
        .collect();
    valid_rules.sort_by(|a, b| b.from.len().cmp(&a.from.len()).then(total_len(b).cmp(&total_len(a))));
    let mut valid_splits: Vec<&Replacement> =
        base.splitting_replacements.iter().filter(|r| r.applies(is_boundary)).collect();
    valid_splits.sort_by_key(|r| std::cmp::Reverse(total_len(r)));

    let mut output = Vec::new();
    let mut idx = 0;
    while idx < input.len() {
        let mut replaced = false;
        for rule in &valid_rules {
            let from = &rule.from;
            if from.is_empty() || idx + from.len() > input.len() {
                continue;
            }
            let mut captures: HashMap<String, Vec<String>> = HashMap::new();
            let matched = from.iter().zip(&input[idx..]).all(|(rule_ph, actual)| {
                let base_rule = base_group_of(trim_parens(rule_ph));
                if this.is_group_keyword(base_rule) {
                    if this.is_group_match(rule_ph, actual) {
                        captures.entry(base_rule.to_string()).or_default().push(actual.clone());
                        true
                    } else {
                        false
                    }
                } else {
                    rule_ph == actual
                }
            });
            if !matched {
                continue;
            }
            let mut capture_indices: HashMap<String, usize> = HashMap::new();
            for to in &rule.to {
                output.push(build_target(this, to, |group| {
                    let captured = captures.get(group).filter(|c| !c.is_empty())?;
                    let index = capture_indices.entry(group.to_string()).or_insert(0);
                    let phoneme = captured[(*index).min(captured.len() - 1)].clone();
                    *index += 1;
                    Some(phoneme)
                }));
            }
            idx += from.len();
            replaced = true;
            break;
        }
        if replaced {
            continue;
        }
        let current = input[idx].clone();
        let split_rule = valid_splits.iter().filter(|r| r.from.len() == 1).find(|rule| {
            let rule_ph = &rule.from[0];
            let base_rule = base_group_of(trim_parens(rule_ph));
            if this.is_group_keyword(base_rule) {
                this.is_group_match(rule_ph, &current)
            } else {
                *rule_ph == current
            }
        });
        match split_rule.filter(|r| !r.to.is_empty()) {
            Some(rule) => {
                for to in &rule.to {
                    output.push(build_target(this, to, |_| Some(current.clone())));
                }
            }
            None => output.push(current),
        }
        idx += 1;
    }
    output
}

fn apply_boundary_replacements_to_syllable<T: SyllableBased + ?Sized>(this: &T, mut syllable: Syllable) -> Syllable {
    let base = this.base();
    if base.merging_replacements.is_empty() && base.splitting_replacements.is_empty() {
        return syllable;
    }
    let has_prev_v = !syllable.prev_v.is_empty();
    let has_v = !syllable.v.is_empty();
    let mut current = vec![if has_prev_v { syllable.prev_v.clone() } else { NULL_PLACEHOLDER.to_string() }];
    current.extend(syllable.cc.iter().cloned());
    if has_v {
        current.push(syllable.v.clone());
    }
    let is_boundary = (has_prev_v && syllable.position == 0) || !has_prev_v;
    let mut output = this.apply_replacements(current, is_boundary);

    let mut new_prev_v = String::new();
    let mut new_v = String::new();
    let mut new_cc = Vec::new();
    if !output.is_empty() {
        let first = output.remove(0);
        if first != NULL_PLACEHOLDER {
            new_prev_v = first;
        }
        if has_v && !output.is_empty() {
            let vowels = this.get_vowels();
            let v_index = (0..output.len()).rev().find(|&i| contains(&vowels, &output[i])).unwrap_or(output.len() - 1);
            new_v = output[v_index].clone();
            new_cc.extend(output[..v_index].iter().cloned());
        } else {
            new_cc = output;
        }
    }
    syllable.prev_v = new_prev_v;
    syllable.cc = new_cc;
    syllable.v = new_v;
    syllable
}

fn apply_boundary_replacements_to_ending<T: SyllableBased + ?Sized>(this: &T, mut ending: Ending) -> Ending {
    let base = this.base();
    if base.merging_replacements.is_empty() && base.splitting_replacements.is_empty() {
        return ending;
    }
    let mut current = vec![if ending.prev_v.is_empty() { NULL_PLACEHOLDER.to_string() } else { ending.prev_v.clone() }];
    current.extend(ending.cc.iter().cloned());
    current.push(if ending.has_tail() { ending.tail.clone() } else { NULL_PLACEHOLDER.to_string() });
    let mut output = this.apply_replacements(current, true);

    let mut new_prev_v = String::new();
    let mut new_tail = String::new();
    if !output.is_empty() {
        let first = output.remove(0);
        if first != NULL_PLACEHOLDER {
            new_prev_v = first;
        }
    }
    if let Some(last) = output.pop() {
        if last != NULL_PLACEHOLDER {
            new_tail = last;
        }
    }
    ending.prev_v = new_prev_v;
    ending.cc = output;
    ending.tail = new_tail;
    ending
}

pub fn default_assign_all_affixes<T: SyllableBased + ?Sized>(
    this: &T,
    mut phonemes: Vec<Phoneme>,
    notes: &[Note],
    prevs: &[Note],
    attrs: &[PhonemeAttributes],
) -> Vec<Phoneme> {
    let base = this.base();
    let Some(singer) = base.singer.as_ref() else {
        return phonemes;
    };
    let mut note_index = 0;
    for (i, phoneme) in phonemes.iter_mut().enumerate() {
        let attr = attrs.iter().find(|a| a.index == i as i32).cloned().unwrap_or_default();
        let mut alt_value = attr.alternate.or_else(|| base.ctx.parent_alternate());
        let mut alt = alt_value.map(|a| a.to_string()).unwrap_or_default();
        if alt.is_empty() {
            if let Some(expr) = phoneme.expressions.iter().find(|e| e.abbr == abbr::ALT) {
                if expr.value > 0.0 {
                    alt_value = Some(expr.value as i32);
                    alt = (expr.value as i32).to_string();
                }
            }
        }
        let color = attr.voice_color.clone().unwrap_or_else(|| base.ctx.parent_voice_color());
        let tone_shift = attr.tone_shift.unwrap_or_else(|| base.ctx.parent_tone_shift());

        while note_index < notes.len() - 1 && notes[note_index].position - notes[0].position < phoneme.position {
            note_index += 1;
        }
        let note_start = notes[note_index].position - notes[0].position;
        let tone = if phoneme.position < note_start {
            if note_index > 0 {
                notes[note_index - 1].tone
            } else if let Some(prev) = prevs.last() {
                prev.tone
            } else {
                notes[note_index].tone
            }
        } else {
            notes[note_index].tone
        };

        let tone = tone + tone_shift;
        let validated = this.validate_alias(&phoneme.phoneme, tone);
        let mut mapped = map_phoneme(&validated, tone, &color, &alt, singer);
        if !alt.is_empty() && alt != "0" && mapped == validated {
            if let Some(oto) = singer.try_get_mapped_oto(&format!("{validated}{alt}"), tone, Some(&color)) {
                mapped = oto.alias.clone();
            }
        }
        phoneme.phoneme = mapped;
        if let Some(value) = alt_value.filter(|&v| v > 0) {
            phoneme.expressions.retain(|e| e.abbr != abbr::ALT);
            phoneme.expressions.push(PhonemeExpression { abbr: abbr::ALT.to_string(), value: value as f32 });
        }
    }
    phonemes
}

/// Reads symbols, applies replacements and extension notes, and finds the vowels.
fn get_symbols_and_vowels<T: SyllableBased + ?Sized>(this: &mut T, notes: &[Note]) -> Option<(Vec<String>, Vec<usize>, Vec<Note>)> {
    let mut symbols = this.get_symbols(&notes[0])?;
    if symbols.is_empty() {
        symbols = vec![String::new()];
    }
    let symbols = this.apply_replacements(symbols, false);
    let symbols = apply_extensions(this, &symbols, notes);
    let mut vowel_ids = extract_vowels(this, &symbols);
    if vowel_ids.is_empty() {
        vowel_ids.push(symbols.len().saturating_sub(1));
    }
    let notes = if notes.len() < vowel_ids.len() { this.handle_not_enough_notes(notes, &vowel_ids) } else { notes.to_vec() };
    Some((symbols, vowel_ids, notes))
}

fn apply_extensions<T: SyllableBased + ?Sized>(this: &T, symbols: &[String], notes: &[Note]) -> Vec<String> {
    let mut vowel_ids = extract_vowels(this, symbols);
    if vowel_ids.is_empty() {
        vowel_ids.push(symbols.len().saturating_sub(1));
    }
    let mut new_symbols = Vec::new();
    let mut last_vowel_i = 0;
    new_symbols.extend(symbols.iter().take(vowel_ids[0] + 1).cloned());
    let mut i = 1;
    while i < notes.len() && last_vowel_i + 1 < vowel_ids.len() {
        if !this.is_syllable_vowel_extension_note(&notes[i]) {
            let prev_vowel = vowel_ids[last_vowel_i];
            last_vowel_i += 1;
            let vowel = vowel_ids[last_vowel_i];
            new_symbols.extend(symbols.iter().skip(prev_vowel + 1).take(vowel - prev_vowel).cloned());
        } else {
            new_symbols.push(symbols[vowel_ids[last_vowel_i]].clone());
        }
        i += 1;
    }
    new_symbols.extend(symbols.iter().skip(vowel_ids[last_vowel_i] + 1).cloned());
    new_symbols
}

fn extract_vowels<T: SyllableBased + ?Sized>(this: &T, symbols: &[String]) -> Vec<usize> {
    let vowels = this.get_vowels();
    symbols.iter().enumerate().filter(|(_, s)| contains(&vowels, s)).map(|(i, _)| i).collect()
}

fn make_phonemes<T: SyllableBased + ?Sized>(
    this: &T,
    symbols: &[Option<String>],
    container_length: i32,
    position: i32,
    is_ending: bool,
    tone: i32,
    attributes: &[PhonemeAttributes],
    global_start_index: usize,
) -> Vec<RawPhoneme> {
    let count = symbols.len();
    let find_attr = |index: usize| attributes.iter().find(|a| a.index == index as i32).cloned().unwrap_or_default();
    let mut phonemes = vec![RawPhoneme::default(); count];

    let mut true_lengths = vec![0; count];
    for (i, true_length) in true_lengths.iter_mut().enumerate().skip(1) {
        let next_i = count - i;
        let current_i = count - i - 1;
        let next_attr = find_attr(global_start_index + next_i);
        let mut stretch = next_attr.consonant_stretch_ratio.unwrap_or(1.0);
        let override_ratio = symbols[current_i].as_deref().map(|a| this.get_transition_multiplier(a)).unwrap_or(1.0);
        let base_length_ms = if override_ratio != 1.0 {
            stretch *= override_ratio;
            this.get_transition_basic_length_ms_by_constant()
        } else {
            this.get_transition_basic_length_ms_with_attr(symbols[next_i].as_deref().unwrap_or(""), tone, &next_attr)
        };
        *true_length = this.ms_to_tick(base_length_ms * stretch);
    }

    let mut anchor_i = 0;
    if !is_ending && count > 1 {
        if let Some(immediate_consonant) = &symbols[count - 2] {
            if this.is_glide(immediate_consonant) {
                anchor_i = 1;
            }
        }
    }

    for i in 0..count {
        let phoneme_i = count - i - 1;
        let global_index = global_start_index + phoneme_i;
        let p_attr = find_attr(global_index);
        let Some(alias) = &symbols[phoneme_i] else {
            phonemes[phoneme_i] = RawPhoneme::default();
            continue;
        };
        let mut expressions = Vec::new();
        if let Some(ratio) = p_attr.consonant_stretch_ratio {
            expressions.push(PhonemeExpression { abbr: abbr::VEL.to_string(), value: (100.0 - 100.0 * ratio.log2()) as f32 });
        }
        if let Some(alt) = p_attr.alternate.filter(|&a| a > 0) {
            expressions.push(PhonemeExpression { abbr: abbr::ALT.to_string(), value: alt as f32 });
        }
        let position = if i == 0 {
            if is_ending {
                let stretch = p_attr.consonant_stretch_ratio.unwrap_or(1.0);
                let override_ratio = this.get_transition_multiplier(alias);
                if override_ratio != 1.0 {
                    this.ms_to_tick(this.get_transition_basic_length_ms_by_constant() * stretch * override_ratio)
                } else {
                    let base_length_ms = this.get_transition_basic_length_ms_by_oto(alias, tone, &p_attr);
                    if this.no_gap() {
                        50.min(container_length / 3)
                    } else {
                        this.ms_to_tick(base_length_ms)
                    }
                }
            } else {
                -true_lengths[1..=anchor_i].iter().sum::<i32>()
            }
        } else {
            true_lengths[i]
        };
        phonemes[phoneme_i] =
            RawPhoneme { phoneme: Some(alias.clone()), position, expressions };
    }
    scale_phonemes(phonemes, position, container_length)
}

fn scale_phonemes(mut phonemes: Vec<RawPhoneme>, start_position: i32, container_length: i32) -> Vec<RawPhoneme> {
    let mut offset = 0;
    let mut length_modifier = 1.0;
    if container_length > 0 {
        let all_transitions: i32 = phonemes.iter().map(|p| p.position).sum();
        let max_allowed = (container_length as f64 * 0.8) as i32;
        if all_transitions > max_allowed {
            length_modifier = max_allowed as f64 / all_transitions as f64;
        }
    }
    for phoneme in phonemes.iter_mut().rev() {
        if phoneme.phoneme.is_none() {
            continue;
        }
        let final_length = (phoneme.position as f64 * length_modifier) as i32;
        phoneme.position = start_position - final_length - offset;
        offset += final_length;
    }
    phonemes.retain(|p| p.phoneme.is_some());
    phonemes
}

/// Applies the global and singer YAML files and builds the dictionary (`SetSinger` after the singer checks).
fn load_singer_config<T: SyllableBased + ?Sized>(this: &mut T) {
    this.base_mut().dictionary = None;
    if !super::is_loaded(&this.base().singer) {
        this.base_mut().singer_loaded = false;
        return;
    }

    let Some(file_name) = this.yaml_file_name() else {
        let vowels = this.base().backup_vowels.clone().unwrap_or_else(|| this.get_vowels());
        let consonants = this.base().backup_consonants.clone().unwrap_or_else(|| this.get_consonants());
        let base = this.base_mut();
        base.vowels = vowels;
        base.consonants = consonants;
        if let Some(backup) = base.backup_dictionary_replacements.clone() {
            base.dictionary_replacements = backup;
        }
        read_dictionary_and_init(this);
        this.base_mut().singer_loaded = true;
        return;
    };

    let plugin_dir = this.base().ctx.plugin_dir.clone();
    let global_file = (!plugin_dir.as_os_str().is_empty()).then(|| plugin_dir.join(file_name));
    let singer_file = this
        .base()
        .singer
        .as_ref()
        .filter(|s| s.found() && s.loaded() && !s.location().is_empty())
        .map(|s| Path::new(&s.location()).join(file_name));

    if let (Some(global), Some(template)) = (&global_file, this.yaml_template()) {
        if !global.exists() {
            if let Some(dir) = global.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = std::fs::write(global, template) {
                log::error!("[YamlUpdate] Failed to write global template to '{}': {e}", global.display());
            }
        }
    }
    let files: Vec<PathBuf> = global_file.into_iter().chain(singer_file).filter(|f| f.exists()).collect();

    let initial_vowels = this.get_vowels();
    let initial_consonants = this.get_consonants();
    let base = this.base_mut();
    let backup_vowels = base.backup_vowels.get_or_insert(initial_vowels).clone();
    let backup_consonants = base.backup_consonants.get_or_insert(initial_consonants).clone();
    let backup_replacements = base.backup_dictionary_replacements.get_or_insert_with(|| base.dictionary_replacements.clone()).clone();
    let backup_tails = base.backup_diphthong_tails.get_or_insert_with(|| base.diphthong_tails.clone()).clone();
    let backup_splits = base.backup_diphthong_splits.get_or_insert_with(|| base.diphthong_splits.clone()).clone();
    let backup_sustains = base.backup_vowel_sustains.get_or_insert_with(|| base.vowel_sustains.clone()).clone();

    base.vowels = backup_vowels;
    base.consonants = backup_consonants;
    base.tails = vec!["-".to_string()];
    for group in [
        &mut base.fricative,
        &mut base.aspirate,
        &mut base.semivowel,
        &mut base.liquid,
        &mut base.nasal,
        &mut base.stop,
        &mut base.tap,
        &mut base.affricate,
    ] {
        group.clear();
    }
    base.dictionary_replacements = backup_replacements;
    base.diphthong_tails = backup_tails;
    base.diphthong_splits = backup_splits;
    base.merging_replacements.clear();
    base.splitting_replacements.clear();
    base.yaml_fallbacks.clear();
    base.phoneme_overrides.clear();
    base.vowel_sustains = backup_sustains;

    for file in files {
        let Some(data) = load_yaml_cached(&file) else {
            continue;
        };
        if let Err(e) = apply_yaml(base, &data) {
            log::error!("Failed to parse {}: {e}", file.display());
        }
    }

    read_dictionary_and_init(this);
    this.base_mut().singer_loaded = true;
}

fn apply_yaml(base: &mut SyllableBasedState, data: &YamlData) -> anyhow::Result<()> {
    if !data.symbols.is_empty() {
        let of_type = |t: &str| -> Vec<String> {
            data.symbols
                .iter()
                .filter(|(s, ty)| !s.is_empty() && !ty.is_empty() && ty.eq_ignore_ascii_case(t))
                .map(|(s, _)| s.clone())
                .collect()
        };
        let yaml_vowels: Vec<String> = of_type("vowel").into_iter().chain(of_type("diphthong")).collect();
        base.vowels = distinct_concat(yaml_vowels, &base.vowels);
        base.tails = distinct_concat(of_type("tail"), &base.tails);
        let mut yaml_consonants = Vec::new();
        for (name, group) in [
            ("fricative", &mut base.fricative),
            ("aspirate", &mut base.aspirate),
            ("semivowel", &mut base.semivowel),
            ("liquid", &mut base.liquid),
            ("nasal", &mut base.nasal),
            ("stop", &mut base.stop),
            ("tap", &mut base.tap),
            ("affricate", &mut base.affricate),
        ] {
            let symbols = of_type(name);
            yaml_consonants.extend(symbols.iter().cloned());
            *group = distinct_concat(symbols, group);
        }
        base.consonants = distinct_concat(yaml_consonants, &base.consonants);

        let mut seen = HashSet::new();
        for diphthong in of_type("diphthong").into_iter().filter(|d| seen.insert(d.clone())) {
            let custom = data
                .diphthongs
                .iter()
                .find(|(from, _)| from.as_deref() == Some(diphthong.as_str()))
                .and_then(|(_, to)| to.clone())
                .filter(|to| !to.is_empty());
            let tail = custom.unwrap_or_else(|| format!("{diphthong}-"));
            base.diphthong_tails.insert(diphthong, tail);
        }
    }

    if let Some(isglides) = data.isglides {
        base.enable_glides = isglides;
    }

    for (symbol, value) in &data.timings {
        let symbol = symbol.clone().ok_or_else(|| anyhow::anyhow!("Value cannot be null. (Parameter 'key')"))?;
        base.phoneme_overrides.insert(symbol, *value);
    }

    if !data.replacements.is_empty() {
        let mut local_merge = Vec::new();
        let mut local_split = Vec::new();
        for raw in &data.replacements {
            let from_key = raw.from_key();
            base.merging_replacements.retain(|r| r.from_key() != from_key);
            base.splitting_replacements.retain(|r| r.from_key() != from_key);
            if raw.from_is_scalar {
                if let Some(from) = raw.from.first() {
                    base.dictionary_replacements.remove(from);
                }
            }
            let clean = Replacement {
                from: raw.from.clone(),
                from_is_scalar: raw.from.len() == 1,
                to: raw.to.clone(),
                r#where: raw.r#where.clone(),
            };
            if clean.from_is_scalar {
                local_split.push(clean);
            } else {
                local_merge.push(clean);
            }
        }
        base.merging_replacements.splice(0..0, local_merge);
        base.splitting_replacements.splice(0..0, local_split);
    }

    let local_fallbacks: Vec<Replacement> =
        data.fallbacks.iter().filter(|f| !f.from.is_empty() && !f.to.is_empty()).cloned().collect();
    base.yaml_fallbacks.splice(0..0, local_fallbacks);

    for (from, to) in &data.diphthongs {
        if let (Some(from), Some(to)) = (from.as_ref().filter(|f| !f.is_empty()), to.as_ref().filter(|t| !t.is_empty())) {
            base.diphthong_tails.insert(from.clone(), to.clone());
        }
    }

    for (symbol, sustain, offset) in &data.vowelsustains {
        if let (Some(symbol), Some(sustain)) =
            (symbol.as_ref().filter(|s| !s.is_empty()), sustain.as_ref().filter(|s| !s.is_empty()))
        {
            base.vowel_sustains.insert(symbol.clone(), (sustain.clone(), *offset));
        }
    }
    Ok(())
}

fn read_dictionary_and_init<T: SyllableBased + ?Sized>(this: &mut T) {
    if this.get_dictionary_name().is_none() && this.yaml_file_name().is_none() {
        return;
    }
    let mut phoneme_symbols = HashMap::new();
    for vowel in this.get_vowels() {
        phoneme_symbols.insert(vowel, true);
    }
    let consonants =
        if this.base().consonants.is_empty() { this.get_consonants() } else { this.base().consonants.clone() };
    for consonant in consonants {
        phoneme_symbols.insert(consonant, false);
    }
    let replacements = this.get_dictionary_phonemes_replacement();
    let dictionary = G2pRemapper::new(this.load_base_dictionary(), phoneme_symbols, replacements, None);
    this.base_mut().dictionary = Some(Arc::new(dictionary));
    this.init();
}

/// Wraps a [`SyllableBased`] implementation as an [`api::Phonemizer`](Phonemizer).
pub struct SyllableBasedPhonemizer<T: SyllableBased>(pub T);

impl<T: SyllableBased> SyllableBasedPhonemizer<T> {
    fn prepare(&mut self, ctx: &PhonemizerContext) {
        let this = &mut self.0;
        this.base_mut().ctx = ctx.clone();
        if this.base().needs_load {
            this.base_mut().needs_load = false;
            load_singer_config(this);
        }
    }
}

impl<T: SyllableBased> Phonemizer for SyllableBasedPhonemizer<T> {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let base = self.0.base_mut();
        let same = match (&base.singer, &singer) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if base.singer_loaded && same {
            return Ok(());
        }
        base.singer = singer;
        base.dictionary = None;
        base.singer_loaded = false;
        base.needs_load = true;
        Ok(())
    }

    fn set_up(&mut self, _notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.prepare(ctx);
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        _prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        self.prepare(ctx);
        Ok(process(&mut self.0, notes, next_neighbour, prevs))
    }
}

fn process<T: SyllableBased>(this: &mut T, notes: &[Note], next_neighbour: Option<&Note>, prevs: &[Note]) -> PhonemizerResult {
    this.base_mut().error.clear();
    if !super::is_loaded(&this.base().singer) {
        return PhonemizerResult::simple("");
    }
    let main_note = &notes[0];
    if let Some(alias) = main_note.lyric.strip_prefix(FORCED_ALIAS_SYMBOL) {
        return PhonemizerResult::simple(alias);
    }
    this.base_mut().runtime_glides.clear();

    let next_ending = next_neighbour.and_then(|n| this.make_ending(std::slice::from_ref(n)));
    let prev_ending = this.make_ending(prevs);
    let Some(syllables) = this.make_syllables(notes, prev_ending, next_ending) else {
        return PhonemizerResult::simple(this.base().error.clone());
    };

    let mut predicted_bases = Vec::with_capacity(syllables.len());
    for syllable in &syllables {
        let modified = apply_boundary_replacements_to_syllable(this, syllable.clone());
        if contains(&this.base().tails, &modified.v) {
            predicted_bases.push(modified.v);
        } else {
            let v = modified.v.clone();
            let phonemes = this.process_syllable(modified);
            predicted_bases.push(phonemes.last().cloned().flatten().unwrap_or(v));
        }
    }

    struct Bucket {
        symbols: Vec<Option<String>>,
        duration: i32,
        position: i32,
        is_ending: bool,
        tone: i32,
        vowel: String,
    }
    let mut all_symbols: Vec<Option<String>> = Vec::new();
    let mut buckets: Vec<Bucket> = Vec::new();
    let mut running_prev_base = String::new();

    for (i, syllable) in syllables.iter().enumerate() {
        let mut syllable = syllable.clone();
        syllable.prev_base_phoneme = Some(running_prev_base.clone());
        syllable.next_base_phoneme = Some(predicted_bases.get(i + 1).cloned().unwrap_or_default());
        let is_slur_note = i < notes.len() && this.is_syllable_vowel_extension_note(&notes[i]);
        let modified = if is_slur_note && syllable.prev_v == syllable.v {
            syllable
        } else {
            apply_boundary_replacements_to_syllable(this, syllable)
        };

        if contains(&this.base().tails, &modified.v) {
            let ending = Ending {
                prev_v: modified.prev_v.clone(),
                cc: modified.cc.clone(),
                tail: modified.v.clone(),
                position: modified.position,
                duration: modified.duration,
                tone: modified.tone,
                attr: modified.attr.clone(),
            };
            let ending_phonemes = this.process_ending(ending);
            if !ending_phonemes.is_empty() {
                all_symbols.extend(ending_phonemes.iter().cloned());
                buckets.push(Bucket {
                    symbols: ending_phonemes,
                    duration: modified.duration,
                    position: modified.position,
                    is_ending: false,
                    tone: modified.tone,
                    vowel: String::new(),
                });
            }
            running_prev_base = modified.v;
            continue;
        }

        let (duration, position, tone, vowel) = (modified.duration, modified.position, modified.tone, modified.v.clone());
        let syllable_phonemes = this.process_syllable(modified);
        if !syllable_phonemes.is_empty() {
            running_prev_base = syllable_phonemes.last().cloned().flatten().unwrap_or_default();
            all_symbols.extend(syllable_phonemes.iter().cloned());
            buckets.push(Bucket { symbols: syllable_phonemes, duration, position, is_ending: false, tone, vowel });
        }
    }

    if next_neighbour.is_none() {
        if let Some(ending) = this.make_ending(notes) {
            let tone = ending.tone;
            let modified = apply_boundary_replacements_to_ending(this, ending);
            let (duration, position) = (modified.duration, modified.position);
            let ending_phonemes = this.process_ending(modified);
            if !ending_phonemes.is_empty() {
                all_symbols.extend(ending_phonemes.iter().cloned());
                buckets.push(Bucket { symbols: ending_phonemes, duration, position, is_ending: true, tone, vowel: String::new() });
            }
        }
    }

    let mut working_attributes = main_note.phoneme_attributes.clone();
    this.sync_attributes(notes, &all_symbols, 0, &mut working_attributes);

    let mut phonemes: Vec<RawPhoneme> = Vec::new();
    let mut global_index = 0;
    for bucket in &buckets {
        let mut made = make_phonemes(
            this,
            &bucket.symbols,
            bucket.duration,
            bucket.position,
            bucket.is_ending,
            bucket.tone,
            &working_attributes,
            global_index,
        );
        let mut count = made.len();
        if !bucket.is_ending {
            if let Some(base_phoneme) = made.last() {
                let base_alias = base_phoneme.phoneme.clone().unwrap_or_default();
                let sustains = &this.base().vowel_sustains;
                let sustain = sustains
                    .get(&base_alias)
                    .or_else(|| (!bucket.vowel.is_empty()).then(|| sustains.get(&bucket.vowel)).flatten())
                    .cloned();
                if let Some((sustain, offset)) = sustain {
                    let mapped = this.validate_alias(&sustain, bucket.tone);
                    if this.has_oto(&mapped, bucket.tone) || this.has_oto(&sustain, bucket.tone) {
                        let offset_ticks = this.ms_to_tick(this.get_transition_basic_length_ms_by_constant() * offset);
                        made.push(RawPhoneme {
                            phoneme: Some(sustain),
                            position: base_phoneme.position + offset_ticks,
                            expressions: Vec::new(),
                        });
                        count += 1;
                    }
                }
            }
        }
        phonemes.extend(made);
        global_index += count;
    }

    let phonemes: Vec<Phoneme> = phonemes
        .into_iter()
        .enumerate()
        .map(|(i, p)| Phoneme {
            index: Some(i as i32),
            phoneme: p.phoneme.unwrap_or_default(),
            position: p.position,
            error: None,
            expressions: p.expressions,
        })
        .collect();
    PhonemizerResult { phonemes: this.assign_all_affixes(phonemes, notes, prevs, &working_attributes) }
}
