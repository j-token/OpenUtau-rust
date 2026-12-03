//! `ChineseCVVPlusPhonemizer`: CVV banks with tail vowels, configured by the bank's zhcvvplus.yaml.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use indexmap::IndexMap;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use serde_yaml::Value;

use crate::base::chinese::{romanize, RomanizingPhonemizer};
use crate::base::{alt_suffix, attr_at, mapped_oto, resolve_attributes};
use crate::util::utf16_len;
use crate::yaml_util;

const CONFIG_FILE: &str = "zhcvvplus.yaml";

/// What YamlDotNet writes for a default `ChineseCVVPlusConfigYaml`, sequences in flow style.
const DEFAULT_CONFIG_YAML: &str = "VowelTailPrefix: _
UseSingleNasalVowel: false
UseSingleMultipleVowel: false
UseRetan: false
SupportedTailBreath: ['-']
ConsonantDict: [zh, ch, sh, b, p, m, f, d, t, n, l, z, c, s, r, j, q, x, g, k, h]
SingleVowelDict: [a, o, e, i, u, v, er]
NasalVowelDict: [an, en, ang, eng, ong, ian, iang, ing, iong, uan, uen, un, uang, ueng, van, vn]
MultipleVowelDict: [ai, ei, ao, ou, ia, iao, ie, iou, ua, uo, uai, uei, ui, ve]
FastTailVowelTimingTick: 100
SingleVowelsReferenceTimimgTick: 480
FastTailVowelDict:
  ia: ia
  ie: ie
  ua: ua
  uo: uo
  ve: ve
SlowTailVowelDict:
  ai: ai
  ei: ei
  ao: ao
  ou: ou
  an: an
  en: en
  ang: ang
  eng: eng
  ong: ong
  iao: ao
  iu: ou
  iou: ou
  ian: ian
  in: in
  iang: ang
  ing: ing
  iong: ong
  uai: ai
  ui: ei
  uei: ei
  uan: an
  un: uen
  uang: ang
  ueng: eng
  van: en
  vn: vn
";

/// A YamlDotNet `string[]` field: the list or its items may be null.
type NullableList = Option<Vec<Option<String>>>;

/// `ChineseCVVPlusConfigYaml`. Fields stay nullable because YamlDotNet stores a null YAML value, and
/// the C# only fails when the phonemizer later reads that field.
#[derive(Clone, Debug)]
struct Config {
    vowel_tail_prefix: Option<String>,
    use_single_nasal_vowel: bool,
    use_single_multiple_vowel: bool,
    use_retan: bool,
    supported_tail_breath: NullableList,
    consonant_dict: NullableList,
    single_vowel_dict: NullableList,
    nasal_vowel_dict: NullableList,
    multiple_vowel_dict: NullableList,
    fast_tail_vowel_timing_tick: i32,
    single_vowels_reference_timimg_tick: i32,
    fast_tail_vowel_dict: Option<IndexMap<String, String>>,
    slow_tail_vowel_dict: Option<IndexMap<String, String>>,
}

fn list(items: &[&str]) -> NullableList {
    Some(items.iter().map(|s| Some(s.to_string())).collect())
}

fn dict(pairs: &[(&str, &str)]) -> Option<IndexMap<String, String>> {
    Some(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

impl Default for Config {
    fn default() -> Self {
        Config {
            vowel_tail_prefix: Some("_".into()),
            use_single_nasal_vowel: false,
            use_single_multiple_vowel: false,
            use_retan: false,
            supported_tail_breath: list(&["-"]),
            consonant_dict: list(&[
                "zh", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "z", "c", "s", "r", "j", "q", "x", "g", "k", "h",
            ]),
            single_vowel_dict: list(&["a", "o", "e", "i", "u", "v", "er"]),
            nasal_vowel_dict: list(&[
                "an", "en", "ang", "eng", "ong", "ian", "iang", "ing", "iong", "uan", "uen", "un", "uang", "ueng", "van", "vn",
            ]),
            multiple_vowel_dict: list(&[
                "ai", "ei", "ao", "ou", "ia", "iao", "ie", "iou", "ua", "uo", "uai", "uei", "ui", "ve",
            ]),
            fast_tail_vowel_timing_tick: 100,
            single_vowels_reference_timimg_tick: 480,
            fast_tail_vowel_dict: dict(&[("ia", "ia"), ("ie", "ie"), ("ua", "ua"), ("uo", "uo"), ("ve", "ve")]),
            slow_tail_vowel_dict: dict(&[
                ("ai", "ai"), ("ei", "ei"), ("ao", "ao"), ("ou", "ou"), ("an", "an"), ("en", "en"), ("ang", "ang"),
                ("eng", "eng"), ("ong", "ong"), ("iao", "ao"), ("iu", "ou"), ("iou", "ou"), ("ian", "ian"),
                ("in", "in"), ("iang", "ang"), ("ing", "ing"), ("iong", "ong"), ("uai", "ai"), ("ui", "ei"),
                ("uei", "ei"), ("uan", "an"), ("un", "uen"), ("uang", "ang"), ("ueng", "eng"), ("van", "en"),
                ("vn", "vn"),
            ]),
        }
    }
}

fn is_null(value: &Value) -> bool {
    matches!(value, Value::Null)
}

fn yaml_string(value: &Value) -> anyhow::Result<Option<String>> {
    if is_null(value) {
        return Ok(None);
    }
    yaml_util::scalar(value).map(Some).context("expected a scalar")
}

/// YamlDotNet's boolean scalars; null leaves `false`.
fn yaml_bool(value: &Value) -> anyhow::Result<bool> {
    if let Value::Bool(b) = value {
        return Ok(*b);
    }
    match yaml_string(value)?.map(|s| s.to_ascii_lowercase()).as_deref() {
        None => Ok(false),
        Some("true" | "yes" | "y" | "on") => Ok(true),
        Some("false" | "no" | "n" | "off") => Ok(false),
        Some(other) => anyhow::bail!("invalid boolean {other}"),
    }
}

/// YamlDotNet's integer scalars: underscores, a sign, `0x` hex, `0b` binary and leading-zero octal;
/// null leaves 0.
fn yaml_int(value: &Value) -> anyhow::Result<i32> {
    if let Value::Number(n) = value {
        return n.as_i64().and_then(|v| i32::try_from(v).ok()).context("invalid integer");
    }
    let Some(text) = yaml_string(value)? else {
        return Ok(0);
    };
    let text = text.trim().replace('_', "");
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(&text)),
    };
    let magnitude = if let Some(hex) = digits.strip_prefix("0x") {
        i64::from_str_radix(hex, 16)
    } else if let Some(binary) = digits.strip_prefix("0b") {
        i64::from_str_radix(binary, 2)
    } else if digits.len() > 1 && digits.starts_with('0') {
        i64::from_str_radix(&digits[1..], 8)
    } else {
        digits.parse::<i64>()
    }
    .with_context(|| format!("invalid integer {text}"))?;
    let signed = if negative { -magnitude } else { magnitude };
    i32::try_from(signed).context("integer out of range")
}

fn yaml_list(value: &Value) -> anyhow::Result<NullableList> {
    if is_null(value) {
        return Ok(None);
    }
    let items = value.as_sequence().context("expected a sequence")?;
    items.iter().map(yaml_string).collect::<anyhow::Result<Vec<_>>>().map(Some)
}

/// A null value reads as an empty string: the C# only interpolates the values.
fn yaml_dict(value: &Value) -> anyhow::Result<Option<IndexMap<String, String>>> {
    if is_null(value) {
        return Ok(None);
    }
    let mapping = value.as_mapping().context("expected a mapping")?;
    let mut dict = IndexMap::new();
    for (key, value) in mapping {
        let key = yaml_string(key)?.context("null dictionary key")?;
        let value = yaml_string(value)?.unwrap_or_default();
        anyhow::ensure!(dict.insert(key, value).is_none(), "duplicate dictionary key");
    }
    Ok(Some(dict))
}

/// `Deserializer.Deserialize<ChineseCVVPlusConfigYaml>`: `None` for an empty document. Unknown keys
/// and values that do not convert fail, as in YamlDotNet.
fn parse_config(text: &str) -> anyhow::Result<Option<Config>> {
    let document = yaml_util::parse(text)?;
    if is_null(&document) {
        return Ok(None);
    }
    let mapping = document.as_mapping().context("expected a mapping")?;
    let mut config = Config::default();
    for (key, value) in mapping {
        let key = yaml_util::scalar(key).unwrap_or_default();
        match key.as_str() {
            "VowelTailPrefix" => config.vowel_tail_prefix = yaml_string(value)?,
            "UseSingleNasalVowel" => config.use_single_nasal_vowel = yaml_bool(value)?,
            "UseSingleMultipleVowel" => config.use_single_multiple_vowel = yaml_bool(value)?,
            "UseRetan" => config.use_retan = yaml_bool(value)?,
            "SupportedTailBreath" => config.supported_tail_breath = yaml_list(value)?,
            "ConsonantDict" => config.consonant_dict = yaml_list(value)?,
            "SingleVowelDict" => config.single_vowel_dict = yaml_list(value)?,
            "NasalVowelDict" => config.nasal_vowel_dict = yaml_list(value)?,
            "MultipleVowelDict" => config.multiple_vowel_dict = yaml_list(value)?,
            "FastTailVowelTimingTick" => config.fast_tail_vowel_timing_tick = yaml_int(value)?,
            "SingleVowelsReferenceTimimgTick" => config.single_vowels_reference_timimg_tick = yaml_int(value)?,
            "FastTailVowelDict" => config.fast_tail_vowel_dict = yaml_dict(value)?,
            "SlowTailVowelDict" => config.slow_tail_vowel_dict = yaml_dict(value)?,
            _ => anyhow::bail!("Property '{key}' not found on type ChineseCVVPlusConfigYaml"),
        }
    }
    Ok(Some(config))
}

fn contains(list: &NullableList, value: &str) -> anyhow::Result<bool> {
    let list = list.as_ref().context("list is null")?;
    Ok(list.iter().any(|item| item.as_deref() == Some(value)))
}

impl Config {
    /// `TailVowels`: the fast and slow tail vowels together; a vowel listed in both fails.
    fn tail_vowels(&self) -> anyhow::Result<HashMap<&str, &str>> {
        let fast = self.fast_tail_vowel_dict.as_ref().context("FastTailVowelDict is null")?;
        let slow = self.slow_tail_vowel_dict.as_ref().context("SlowTailVowelDict is null")?;
        let mut tails = HashMap::new();
        for (vowel, tail) in fast.iter().chain(slow) {
            anyhow::ensure!(tails.insert(vowel.as_str(), tail.as_str()).is_none(), "duplicate tail vowel {vowel}");
        }
        Ok(tails)
    }

    /// `Consonants`: longest first, keeping the listed order among equal lengths.
    fn consonants(&self) -> anyhow::Result<Vec<&str>> {
        let list = self.consonant_dict.as_ref().context("ConsonantDict is null")?;
        let mut consonants = list.iter().map(|c| c.as_deref().context("null consonant")).collect::<anyhow::Result<Vec<_>>>()?;
        consonants.sort_by_key(|c| std::cmp::Reverse(utf16_len(c)));
        Ok(consonants)
    }

    /// `GetLyricVowel`: leading non-letters are kept as a prefix, the consonant is removed from the
    /// first two characters, and y/w spellings become i/u/v.
    fn lyric_vowel(&self, lyric: &str) -> anyhow::Result<String> {
        let mut initial_prefix = String::new();
        let mut rest = lyric;
        loop {
            let first = rest.chars().next().context("Sequence contains no elements")?;
            // `char.IsLetter` (letter categories), approximated by the Alphabetic property.
            if first.is_alphabetic() {
                break;
            }
            initial_prefix.push(first);
            rest = &rest[first.len_utf8()..];
            if rest.is_empty() {
                return Ok(String::new());
            }
        }

        let split = rest.char_indices().nth(2).map_or(rest.len(), |(i, _)| i);
        let (mut prefix, suffix) = (rest[..split].to_string(), &rest[split..]);
        for consonant in self.consonants()? {
            // `string.Replace` with an empty old value throws.
            anyhow::ensure!(!consonant.is_empty(), "String cannot be of zero length");
            if prefix.starts_with(consonant) {
                prefix = prefix.replace(consonant, "");
            }
        }
        let vowel = format!("{prefix}{suffix}").replace("yu", "v").replace('y', "i").replace('w', "u");
        Ok(format!("{initial_prefix}{}", vowel.trim()))
    }
}

/// `TryGetMappedOto` with `phoneme + alt`, then the phoneme, then the phoneme without the tone shift.
fn mapped_alias(singer: &SingerRef, phoneme: &str, note: &Note, ctx: &PhonemizerContext) -> Option<String> {
    let attr = resolve_attributes(&attr_at(note, 0), ctx);
    let alt = alt_suffix(attr.alt);
    let shifted_tone = note.tone + attr.shift;
    mapped_oto(singer, &format!("{phoneme}{alt}"), shifted_tone, &attr.color)
        .or_else(|| mapped_oto(singer, phoneme, shifted_tone, &attr.color))
        .or_else(|| mapped_oto(singer, phoneme, note.tone, &attr.color))
        .map(|oto| oto.alias.clone())
}

/// Writes the default config, with the platform's line breaks like .NET's emitter.
fn create_config(path: &Path) -> std::io::Result<()> {
    log::info!("Cannot Find zhcvvplus.yaml, creating a new one...");
    let content = if cfg!(windows) { DEFAULT_CONFIG_YAML.replace('\n', "\r\n") } else { DEFAULT_CONFIG_YAML.to_string() };
    std::fs::write(path, content)?;
    log::info!("New zhcvvplus.yaml created with default values.");
    Ok(())
}

fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let encoding = encoding_rs::Encoding::for_bom(&bytes).map_or(encoding_rs::UTF_8, |(encoding, _)| encoding);
    Ok(encoding.decode(&bytes).0.into_owned())
}

#[derive(Default)]
pub struct ChineseCvvPlus {
    singer: Option<SingerRef>,
    config: Option<Config>,
}

impl ChineseCvvPlus {
    fn try_process(
        &self,
        notes: &[Note],
        prev_neighbour: Option<&Note>,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let config = self.config.as_ref().context("config is null")?;
        let note = &notes[0];
        let singer = self.singer.as_ref();
        let oto_alias = |phoneme: &str| -> anyhow::Result<String> {
            let singer = singer.context("singer is null")?;
            Ok(mapped_alias(singer, phoneme, note, ctx).unwrap_or_else(|| phoneme.to_string()))
        };
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let mut phoneme = note.lyric.clone();
        let lyric_vowel = config.lyric_vowel(&note.lyric)?;

        if let Some(hint) = &note.phonetic_hint {
            let hints: Vec<&str> = hint.split(',').collect();
            let count = hints.len() as i32;
            let phonemes = hints
                .iter()
                .enumerate()
                .map(|(index, hint)| {
                    let position = total_duration - (total_duration / count) * (count - index as i32);
                    Ok(Phoneme::new(oto_alias(hint.trim())?, position))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            return Ok(PhonemizerResult { phonemes });
        }

        if contains(&config.supported_tail_breath, &phoneme)? {
            if let Some(prev) = prev_neighbour {
                let alias = oto_alias(&format!("{} {phoneme}", config.lyric_vowel(&prev.lyric)?))?;
                return Ok(PhonemizerResult::simple(alias));
            }
        }

        if config.use_retan && prev_neighbour.is_none() {
            let retan = format!("- {phoneme}");
            let singer = singer.context("singer is null")?;
            if mapped_alias(singer, &retan, note, ctx).is_some() {
                phoneme = oto_alias(&retan)?;
            }
        }

        let tail_vowels = config.tail_vowels()?;
        if let Some(tail) = tail_vowels.get(lyric_vowel.as_str()) {
            let tail_phoneme = format!("{}{tail}", config.vowel_tail_prefix.as_deref().unwrap_or(""));
            let is_nasal = || contains(&config.nasal_vowel_dict, &lyric_vowel);
            let is_multiple = || contains(&config.multiple_vowel_dict, &lyric_vowel);
            let is_short = total_duration <= config.single_vowels_reference_timimg_tick;
            let short_single_allowed =
                is_short && ((config.use_single_nasal_vowel && is_nasal()?) || (config.use_single_multiple_vowel && is_multiple()?));
            let needs_tail = short_single_allowed
                || (!config.use_single_nasal_vowel && is_nasal()?)
                || (!config.use_single_multiple_vowel && is_multiple()?);
            if needs_tail {
                let is_fast = config.fast_tail_vowel_dict.as_ref().is_some_and(|fast| fast.contains_key(&lyric_vowel));
                let tail_position =
                    if is_fast { config.fast_tail_vowel_timing_tick } else { total_duration - total_duration / 3 };
                return Ok(PhonemizerResult {
                    phonemes: vec![Phoneme::new(oto_alias(&phoneme)?, 0), Phoneme::new(oto_alias(&tail_phoneme)?, tail_position)],
                });
            }
        }

        Ok(PhonemizerResult::simple(oto_alias(&phoneme)?))
    }
}

impl Phonemizer for ChineseCvvPlus {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let Some(singer) = singer else {
            return Ok(());
        };
        let config_path = Path::new(&singer.location()).join(CONFIG_FILE);
        if !config_path.is_file() {
            create_config(&config_path)?;
        }
        let loaded = read_text(&config_path).map_err(anyhow::Error::from).and_then(|text| parse_config(&text));
        match loaded {
            Ok(config) => self.config = config,
            Err(e) => {
                log::error!("Failed to load zhcvvplus.yaml (configPath: '{}'): {e}", config_path.display());
                if let Err(e) = create_config(&config_path) {
                    log::error!("Failed to create zhcvvplus.yaml: {e}");
                }
            }
        }
        self.singer = Some(singer);
        if self.config.is_none() {
            log::error!("Failed to load zhcvvplus.yaml, using default settings.");
            self.config = Some(Config::default());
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
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        match self.try_process(notes, prev_neighbour, ctx) {
            Ok(result) => Ok(result),
            Err(e) => {
                log::error!("An error occurred during the phoneme processing in zh cvv+ module. {e}");
                Ok(PhonemizerResult::simple("ERROR"))
            }
        }
    }
}

pub type ChineseCvvPlusPhonemizer = RomanizingPhonemizer<ChineseCvvPlus>;

pub fn chinese_cvv_plus_phonemizer() -> ChineseCvvPlusPhonemizer {
    RomanizingPhonemizer::new(ChineseCvvPlus::default(), romanize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{run_groups_on, single_phoneme_notes, TestSinger};

    #[test]
    fn missing_config_is_created_and_tail_vowels_follow_the_defaults() {
        let singer = TestSinger::temp("zh_cvv_plus", &["zhuang", "_ang", "ji"]);
        let groups = single_phoneme_notes(&["zhuang", "鸡", "ni"], &["C4"; 3], &[""; 3]);

        let aliases = run_groups_on(&mut chinese_cvv_plus_phonemizer(), singer.clone(), &groups);

        assert_eq!(aliases, ["zhuang", "_ang", "ji", "ni"]);
        let written = std::fs::read_to_string(Path::new(&singer.location()).join(CONFIG_FILE)).unwrap();
        assert_eq!(written.replace("\r\n", "\n"), DEFAULT_CONFIG_YAML);
    }

    #[test]
    fn invalid_config_falls_back_to_defaults_and_is_rewritten() {
        let singer = TestSinger::temp("zh_cvv_plus_invalid", &[]);
        let config_path = Path::new(&singer.location()).join(CONFIG_FILE);
        std::fs::write(&config_path, "Unknown: 1").unwrap();
        let groups = single_phoneme_notes(&["ian"], &["C4"], &[""]);

        let aliases = run_groups_on(&mut chinese_cvv_plus_phonemizer(), singer, &groups);

        assert_eq!(aliases, ["ian", "_ian"]);
        assert_eq!(std::fs::read_to_string(&config_path).unwrap().replace("\r\n", "\n"), DEFAULT_CONFIG_YAML);
    }

    #[test]
    fn empty_lyric_yields_error_phoneme() {
        let singer = TestSinger::temp("zh_cvv_plus_error", &[]);
        let groups = single_phoneme_notes(&[""], &["C4"], &[""]);

        let aliases = run_groups_on(&mut chinese_cvv_plus_phonemizer(), singer, &groups);

        assert_eq!(aliases, ["ERROR"]);
    }

    #[test]
    fn default_config_text_parses_to_the_default_config() {
        let config = parse_config(DEFAULT_CONFIG_YAML).unwrap().unwrap();

        assert_eq!(format!("{config:?}"), format!("{:?}", Config::default()));
    }

    #[test]
    fn config_scalars_convert_like_yamldotnet() {
        let config = parse_config("UseRetan: yes\nVowelTailPrefix: 5\nFastTailVowelTimingTick: 0x10\nSingleVowelsReferenceTimimgTick: 010").unwrap().unwrap();

        assert!(config.use_retan);
        assert_eq!(config.vowel_tail_prefix.as_deref(), Some("5"));
        assert_eq!(config.fast_tail_vowel_timing_tick, 16);
        assert_eq!(config.single_vowels_reference_timimg_tick, 8);
    }

    #[test]
    fn config_with_unknown_key_or_bad_value_fails() {
        assert!(parse_config("Unknown: 1").is_err());
        assert!(parse_config("UseRetan: 1").is_err());
        assert!(parse_config("SupportedTailBreath: a").is_err());
        assert!(parse_config("").unwrap().is_none());
    }

    #[test]
    fn lyric_vowel_removes_consonant_and_normalizes_spelling() {
        let config = Config::default();

        assert_eq!(config.lyric_vowel("zhuang").unwrap(), "uang");
        assert_eq!(config.lyric_vowel("qian").unwrap(), "ian");
        assert_eq!(config.lyric_vowel("- yun").unwrap(), "- vn");
        assert_eq!(config.lyric_vowel("wo").unwrap(), "uo");
        assert_eq!(config.lyric_vowel("- ").unwrap(), "");
        assert!(config.lyric_vowel("").is_err());
    }
}
