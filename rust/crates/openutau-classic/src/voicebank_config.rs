use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolSetPreset {
    #[default]
    Unknown,
    Hiragana,
    Arpabet,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SymbolSet {
    pub preset: SymbolSetPreset,
    pub head: String,
    pub tail: String,
}

impl Default for SymbolSet {
    fn default() -> Self {
        SymbolSet { preset: SymbolSetPreset::Unknown, head: "-".into(), tail: "R".into() }
    }
}

/// A voice color or pitch range, picked by the prefix and suffix of its aliases.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subbank {
    #[serde(deserialize_with = "null_as_empty")]
    pub color: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub prefix: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub suffix: String,
    /// Each range is written as "C1-C4" or "C4".
    pub tone_ranges: Option<Vec<String>>,
}

fn null_as_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

/// character.yaml. Field order is the C# declaration order, which is the order they are written in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoicebankConfig {
    pub name: Option<String>,
    pub localized_names: Option<HashMap<String, String>>,
    pub search_terms: Option<Vec<String>>,
    pub singer_type: Option<String>,
    pub text_file_encoding: Option<String>,
    pub image: Option<String>,
    pub portrait: Option<String>,
    pub portrait_opacity: f32,
    pub portrait_height: i32,
    pub author: Option<String>,
    pub voice: Option<String>,
    pub web: Option<String>,
    pub version: Option<String>,
    pub sample: Option<String>,
    pub default_phonemizer: Option<String>,
    pub symbol_set: Option<SymbolSet>,
    pub subbanks: Option<Vec<Subbank>>,
    #[serde(deserialize_with = "openutau_core::util::yaml_bool::deserialize_option")]
    pub use_filename_as_alias: Option<bool>,
}

impl Default for VoicebankConfig {
    fn default() -> Self {
        VoicebankConfig {
            name: None,
            localized_names: None,
            search_terms: None,
            singer_type: None,
            text_file_encoding: None,
            image: None,
            portrait: None,
            portrait_opacity: 0.67,
            portrait_height: 0,
            author: None,
            voice: None,
            web: None,
            version: None,
            sample: None,
            default_phonemizer: None,
            symbol_set: None,
            subbanks: None,
            use_filename_as_alias: None,
        }
    }
}

impl VoicebankConfig {
    pub fn to_yaml(&self) -> Result<String> {
        Ok(openutau_core::format::yaml_writer::to_string(self)?)
    }

    /// Bytes of a saved character.yaml: UTF-8 with a byte order mark, as the C# `StreamWriter` writes it.
    pub fn save_bytes(&self) -> Result<Vec<u8>> {
        let yaml = self.to_yaml()?;
        Ok(crate::text::encode_with_preamble(&openutau_core::util::with_platform_newlines(&yaml), encoding_rs::UTF_8))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.save_bytes()?)?;
        Ok(())
    }

    /// `None` for an empty document, which YamlDotNet deserializes to null.
    pub fn load_str(text: &str) -> Result<Option<VoicebankConfig>> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text.trim().is_empty() {
            return Ok(None);
        }
        Ok(serde_yaml::from_str::<Option<VoicebankConfig>>(text)?)
    }

    pub fn load(path: &Path) -> Result<Option<VoicebankConfig>> {
        let bytes = std::fs::read(path)?;
        Self::load_str(&crate::text::decode(&bytes, encoding_rs::UTF_8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voicebank::Voicebank;

    fn subbank(color: &str, suffix: &str, range: &str) -> Subbank {
        Subbank { color: color.into(), prefix: String::new(), suffix: suffix.into(), tone_ranges: Some(vec![range.into()]) }
    }

    fn create_config() -> VoicebankConfig {
        VoicebankConfig {
            portrait_opacity: 0.75,
            portrait_height: 675,
            sample: Some("sample.wav".into()),
            symbol_set: Some(SymbolSet { preset: SymbolSetPreset::Hiragana, ..Default::default() }),
            subbanks: Some(vec![
                subbank("", "", "C1-C4"),
                subbank("", "D4", "C#4-F4"),
                subbank("", "G4", "F#4-A#4"),
                subbank("", "C5", "B4-B7"),
                subbank("power", "C5P", "B4-B7"),
                subbank("shout", "C5S", "B4-B7"),
            ]),
            ..Default::default()
        }
    }

    #[test]
    fn serialization_matches_csharp_layout() {
        let yaml = create_config().to_yaml().unwrap();

        let expected = r#"portrait_opacity: 0.75
portrait_height: 675
sample: sample.wav
symbol_set:
  preset: hiragana
  head: '-'
  tail: R
subbanks:
- color: ""
  prefix: ""
  suffix: ""
  tone_ranges:
  - C1-C4
- color: ""
  prefix: ""
  suffix: D4
  tone_ranges:
  - C#4-F4
- color: ""
  prefix: ""
  suffix: G4
  tone_ranges:
  - F#4-A#4
- color: ""
  prefix: ""
  suffix: C5
  tone_ranges:
  - B4-B7
- color: power
  prefix: ""
  suffix: C5P
  tone_ranges:
  - B4-B7
- color: shout
  prefix: ""
  suffix: C5S
  tone_ranges:
  - B4-B7
"#;
        assert_eq!(yaml, expected);
    }

    #[test]
    fn round_trip_keeps_yaml() {
        let yaml = create_config().to_yaml().unwrap();

        let config = VoicebankConfig::load_str(&yaml).unwrap().unwrap();

        assert_eq!(config.to_yaml().unwrap(), yaml);
    }

    #[test]
    fn csharp_written_empty_strings_load() {
        let config = VoicebankConfig::load_str("subbanks:\n- color: \"\"\n  prefix: ~\n  suffix: _F4\n").unwrap().unwrap();

        let subbank = &config.subbanks.unwrap()[0];
        assert_eq!(subbank.color, "");
        assert_eq!(subbank.prefix, "");
        assert_eq!(subbank.suffix, "_F4");
        assert_eq!(config.portrait_opacity, 0.67);
    }

    #[test]
    fn blank_search_terms_are_dropped() {
        let config = VoicebankConfig::load_str("\nname: 重音テト\nsearch_terms:\n- kasane\n- teto\n- ' '\n").unwrap().unwrap();
        let mut bank = Voicebank::default();

        crate::voicebank_loader::apply_config(&mut bank, &config);

        assert_eq!(bank.search_terms, vec!["kasane", "teto"]);
        assert_eq!(bank.name, "重音テト");
    }
}
