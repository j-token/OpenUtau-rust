//! `EnunuKoreanPhonemizer.KoreanENUNUSetting`: ko-ENUNU.ini and jamo_dict.yaml in the voicebank
//! folder, created with defaults when missing.
//!
//! The phoneme tables these files configure never reach the UST: C# `KoreanPhonemizerUtil.ModifyLyrics`
//! appends to its own copy of the lyric. Only the files and the errors they raise are ported.

use std::path::Path;

use openutau_classic::ini::read_blocks;
use serde::{Deserialize, Serialize};

const INI_FILE_NAME: &str = "ko-ENUNU.ini";
const YAML_FILE_NAME: &str = "jamo_dict.yaml";
const SETTING_SECTION: &str = "SETTING";
const SEPARATE_SEMIVOWELS_KEY: &str = "Separate semivowels, like 'n y a'(otherwise 'ny a')";

const NULL_REFERENCE: &str = "Object reference not set to an instance of an object.";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JamoData {
    pub grapheme: Option<String>,
    pub phoneme: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JamoDictionary {
    pub first_consonants: Option<Vec<JamoData>>,
    pub plain_vowels: Option<Vec<JamoData>>,
    pub semivowels: Option<Vec<JamoData>>,
    pub final_consonants: Option<Vec<JamoData>>,
}

fn jamo(pairs: &[(&str, &str)]) -> Option<Vec<JamoData>> {
    Some(pairs.iter().map(|(g, p)| JamoData { grapheme: Some(g.to_string()), phoneme: Some(p.to_string()) }).collect())
}

pub fn default_jamo_dictionary() -> JamoDictionary {
    JamoDictionary {
        first_consonants: jamo(&[
            ("ㄱ", "g"), ("ㄲ", "kk"), ("ㄴ", "n"), ("ㄷ", "d"), ("ㄸ", "tt"), ("ㄹ", "r"), ("ㅁ", "m"), ("ㅂ", "b"), ("ㅃ", "pp"), ("ㅅ", "s"),
            ("ㅆ", "ss"), ("ㅇ", ""), ("ㅈ", "j"), ("ㅉ", "jj"), ("ㅊ", "ch"), ("ㅋ", "k"), ("ㅌ", "t"), ("ㅍ", "p"), ("ㅎ", "h"),
        ]),
        plain_vowels: jamo(&[("ㅏ", "a"), ("ㅣ", "i"), ("ㅜ", "u"), ("ㅔ/ㅐ", "e"), ("ㅗ", "o"), ("ㅓ", "eo"), ("ㅡ", "eu")]),
        semivowels: jamo(&[("y", "y"), ("w", "w")]),
        final_consonants: jamo(&[("ㄱ", "K"), ("ㄴ", "N"), ("ㄷ", "T"), ("ㄹ", "L"), ("ㅁ", "M"), ("ㅂ", "P"), ("ㅇ", "NG")]),
    }
}

fn default_ini() -> String {
    format!("[{SETTING_SECTION}]\n{SEPARATE_SEMIVOWELS_KEY}=True\n")
}

/// `SetOrReadThisValue(section, key, false, out value)` on the blocks of the ini file.
fn read_separate_semivowels(ini_text: &str, ini_path: &Path) -> anyhow::Result<bool> {
    let blocks = read_blocks(ini_text, &ini_path.to_string_lossy(), r"\[\w+\]", true)?;
    let header = format!("[{SETTING_SECTION}]");
    let block = blocks.iter().find(|b| b.header == header).ok_or_else(|| anyhow::anyhow!(NULL_REFERENCE))?;
    let line = block
        .lines
        .iter()
        .find(|l| l.line.trim().split('=').next() == Some(SEPARATE_SEMIVOWELS_KEY))
        .ok_or_else(|| anyhow::anyhow!(NULL_REFERENCE))?;
    let value = line.line.trim().split('=').nth(1).ok_or_else(|| anyhow::anyhow!("Index was outside the bounds of the array."))?;
    Ok(value.to_lowercase() == "true")
}

/// `KoreanENUNUSetting.Initialize` and the table lookups of `SetSinger`. Returns whether semivowels
/// are separated. When the ini file has to be created, C# skips reading the jamo dictionary and then
/// dereferences it, so the first call on a voicebank fails.
pub fn initialize(location: &Path) -> anyhow::Result<bool> {
    let ini_path = location.join(INI_FILE_NAME);
    let existing = std::fs::read(&ini_path)
        .ok()
        .map(|bytes| encoding_rs::UTF_8.decode(&bytes).0.into_owned())
        .filter(|text| read_blocks(text, &ini_path.to_string_lossy(), r"\[\w+\]", true).is_ok_and(|blocks| !blocks.is_empty()));
    let Some(ini_text) = existing else {
        log::error!("failed to read {INI_FILE_NAME}, Making new {INI_FILE_NAME}...");
        if let Err(e) = std::fs::write(&ini_path, default_ini()) {
            log::error!("[{INI_FILE_NAME}] Failed to Write new {INI_FILE_NAME}. {e}");
        }
        anyhow::bail!(NULL_REFERENCE);
    };
    let separate_semivowels = read_separate_semivowels(&ini_text, &ini_path)?;

    let yaml_path = location.join(YAML_FILE_NAME);
    let dictionary = match std::fs::read(&yaml_path) {
        Ok(bytes) => serde_yaml::from_str::<Option<JamoDictionary>>(&encoding_rs::UTF_8.decode(&bytes).0)?,
        Err(e) => {
            log::error!("Failed to read {}: {e}", yaml_path.display());
            None
        }
    };
    let dictionary = match dictionary {
        Some(dictionary) => dictionary,
        None => {
            let dictionary = default_jamo_dictionary();
            std::fs::write(&yaml_path, serde_yaml::to_string(&dictionary)?)?;
            dictionary
        }
    };
    let has_all_tables = dictionary.first_consonants.is_some()
        && dictionary.plain_vowels.is_some()
        && dictionary.semivowels.is_some()
        && dictionary.final_consonants.is_some();
    anyhow::ensure!(has_all_tables, NULL_REFERENCE);
    Ok(separate_semivowels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_call_writes_the_ini_and_fails_like_csharp() {
        let dir = tempfile::tempdir().unwrap();

        assert!(initialize(dir.path()).is_err());

        assert_eq!(std::fs::read_to_string(dir.path().join(INI_FILE_NAME)).unwrap(), default_ini());
        assert!(!dir.path().join(YAML_FILE_NAME).exists());
    }

    #[test]
    fn second_call_reads_the_ini_and_writes_the_default_dictionary() {
        let dir = tempfile::tempdir().unwrap();
        let _ = initialize(dir.path());

        let separate = initialize(dir.path()).unwrap();

        assert!(separate);
        let written: JamoDictionary = serde_yaml::from_str(&std::fs::read_to_string(dir.path().join(YAML_FILE_NAME)).unwrap()).unwrap();
        assert_eq!(written, default_jamo_dictionary());
    }

    #[test]
    fn dictionary_without_a_table_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(INI_FILE_NAME), format!("[SETTING]\n{SEPARATE_SEMIVOWELS_KEY}=false\n")).unwrap();
        std::fs::write(dir.path().join(YAML_FILE_NAME), "semivowels: []\n").unwrap();

        assert!(initialize(dir.path()).is_err());
    }

    #[test]
    fn ini_without_the_setting_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(INI_FILE_NAME), "[OTHER]\na=b\n").unwrap();

        assert!(initialize(dir.path()).is_err());
    }
}
