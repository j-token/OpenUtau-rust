//! `EnunuConfig`: enuconfig.yaml of an ENUNU voicebank, or config.yaml of a bare NNSVS model
//! (SimpleENUNU).

use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde::Deserialize;
use serde_yaml::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleFormatEntry {
    pub format: String,
    pub index: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExpressionDetail {
    pub name: String,
    pub kind: String,
    pub min: f32,
    pub max: f32,
    pub default_value: f32,
    pub flag: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnunuExtensions {
    pub ust_editor: Vec<String>,
    pub ust_converter: Vec<String>,
    pub score_editor: Vec<String>,
    pub timing_calculator: Vec<String>,
    pub timing_editor: Vec<String>,
    pub acoustic_calculator: Vec<String>,
    pub acoustic_editor: Vec<String>,
    pub wav_synthesizer: Vec<String>,
    pub wav_editor: Vec<String>,
    pub style_format: IndexMap<String, StyleFormatEntry>,
    pub styles: IndexMap<String, ExpressionDetail>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnunuConfig {
    pub enunu_type: String,
    pub feature_type: String,
    pub table_path: String,
    pub question_path: String,
    pub sample_rate: i32,
    pub frame_period: f64,
    pub unload_subbanks: bool,
    pub extensions: EnunuExtensions,
}

/// The YAML fields, named as YamlDotNet's underscored naming convention reads them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RawEnunuConfig {
    pub enunu_type: Option<String>,
    pub feature_type: Option<String>,
    pub table_path: Option<String>,
    pub question_path: Option<String>,
    pub sample_rate: i32,
    pub frame_period: f64,
    #[serde(deserialize_with = "openutau_core::util::yaml_bool::deserialize")]
    pub unload_subbanks: bool,
    pub extensions: Option<Value>,
}

/// YamlDotNet reads every scalar of an untyped field as a string.
fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn parse_extension(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Sequence(items)) => items.iter().filter_map(scalar_string).collect(),
        Some(value) => scalar_string(value).into_iter().collect(),
        None => Vec::new(),
    }
}

/// An entry is kept when its last field was a usable `format` or `index`.
fn parse_style_format(value: Option<&Value>) -> IndexMap<String, StyleFormatEntry> {
    let mut result = IndexMap::new();
    let Some(Value::Mapping(map)) = value else {
        return result;
    };
    for (key, value) in map {
        let Some(key) = scalar_string(key) else {
            continue;
        };
        let mut entry = StyleFormatEntry::default();
        let mut usable = false;
        if let Value::Mapping(inner) = value {
            for (field, value) in inner {
                let Some(field) = scalar_string(field) else {
                    continue;
                };
                match (field.as_str(), value) {
                    ("format", value) if scalar_string(value).is_some() => {
                        entry.format = scalar_string(value).unwrap();
                        usable = true;
                    }
                    ("index", Value::Sequence(items)) => {
                        for item in items.iter().filter_map(scalar_string) {
                            entry.index.push(item);
                            usable = true;
                        }
                    }
                    _ => usable = false,
                }
            }
        }
        if usable {
            result.insert(key, entry);
        }
    }
    result
}

fn parse_styles(value: Option<&Value>) -> IndexMap<String, ExpressionDetail> {
    let mut result = IndexMap::new();
    let Some(Value::Mapping(map)) = value else {
        return result;
    };
    for (key, value) in map {
        let (Some(key), Value::Mapping(inner)) = (scalar_string(key), value) else {
            continue;
        };
        let mut detail = ExpressionDetail::default();
        for (field, value) in inner {
            let (Some(field), Some(value)) = (scalar_string(field), scalar_string(value)) else {
                continue;
            };
            match field.as_str() {
                "name" => detail.name = value,
                "type" => detail.kind = value,
                "min" => detail.min = value.parse().unwrap_or(detail.min),
                "max" => detail.max = value.parse().unwrap_or(detail.max),
                "default_value" => detail.default_value = value.parse().unwrap_or(detail.default_value),
                "flag" => detail.flag = value,
                _ => {}
            }
        }
        result.insert(key, detail);
    }
    result
}

impl RawEnunuConfig {
    pub fn parse(text: &str) -> anyhow::Result<RawEnunuConfig> {
        Ok(serde_yaml::from_str(text)?)
    }

    pub fn convert(self) -> EnunuConfig {
        let mut extensions = EnunuExtensions::default();
        if let Some(raw) = &self.extensions {
            let field = |name: &str| raw.get(name);
            extensions = EnunuExtensions {
                ust_editor: parse_extension(field("ust_editor")),
                ust_converter: parse_extension(field("ust_converter")),
                score_editor: parse_extension(field("score_editor")),
                timing_calculator: parse_extension(field("timing_calculator")),
                timing_editor: parse_extension(field("timing_editor")),
                acoustic_calculator: parse_extension(field("acoustic_calculator")),
                acoustic_editor: parse_extension(field("acoustic_editor")),
                wav_synthesizer: parse_extension(field("wav_synthesizer")),
                wav_editor: parse_extension(field("wav_editor")),
                style_format: parse_style_format(field("style_format")),
                styles: parse_styles(field("styles")),
            };
        }
        EnunuConfig {
            enunu_type: self.enunu_type.unwrap_or_default(),
            feature_type: self.feature_type.unwrap_or_default(),
            table_path: self.table_path.unwrap_or_default(),
            question_path: self.question_path.unwrap_or_default(),
            sample_rate: self.sample_rate,
            frame_period: self.frame_period,
            unload_subbanks: self.unload_subbanks,
            extensions,
        }
    }
}

impl EnunuConfig {
    /// Whether the server synthesizes the wav (synthe) instead of OpenUtau running WORLD on
    /// spectrogram.npy / aperiodicity.npy. The server skips those files when this is true
    /// (ENUNU.client_reads_world_params is its negation); change both together.
    pub fn uses_synthe(&self) -> bool {
        self.extensions.wav_synthesizer.iter().any(|s| s == "synthe") || self.feature_type == "melf0"
    }

    pub fn load(location: &Path) -> anyhow::Result<EnunuConfig> {
        let config_path = location.join("enuconfig.yaml");
        let config = if config_path.is_file() {
            let mut config = RawEnunuConfig::parse(&std::fs::read_to_string(&config_path)?)?;
            config.enunu_type = Some("ENUNU".into());
            config
        } else {
            let mut config = set_simple_enunu_config(location)?;
            config.enunu_type = Some("SimpleENUNU".into());
            config
        };
        Ok(config.convert())
    }
}

/// Reads config.yaml of an NNSVS model placed in the voicebank folder or its "model" folder.
/// The table and question paths are made relative to the voicebank folder, as `EnunuSinger` joins
/// them with its location.
pub fn set_simple_enunu_config(location: &Path) -> anyhow::Result<RawEnunuConfig> {
    let model_paths = [location.to_path_buf(), location.join("model")];
    let mut config = RawEnunuConfig::default();
    for model_path in &model_paths {
        let config_path = model_path.join("config.yaml");
        if !config_path.is_file() {
            continue;
        }
        config = RawEnunuConfig::parse(&std::fs::read_to_string(&config_path)?)?;
        let configured_table = config.table_path.as_deref().filter(|t| !t.is_empty()).map(|t| full_path(&model_path.join(t)));
        let table = match configured_table {
            Some(table) if table.is_file() => Some(table),
            _ => find_file(&[model_path, location], "table")?,
        };
        let question = find_file(&[model_path, location], "hed")?;
        config.table_path = Some(table.map(|t| relative_path(location, &t)).unwrap_or_default());
        config.question_path = Some(question.map(|q| relative_path(location, &q)).unwrap_or_default());
    }
    Ok(config)
}

/// The first file with the extension, in name order, of the first folder that has one.
fn find_file(directories: &[&Path], extension: &str) -> anyhow::Result<Option<PathBuf>> {
    for directory in directories {
        let mut files: Vec<PathBuf> = std::fs::read_dir(directory)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)))
            .collect();
        files.sort();
        if let Some(file) = files.into_iter().next() {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

/// `Path.GetFullPath`: absolute, with "." and ".." resolved.
fn full_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

fn same_component(a: &Component, b: &Component) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// `Path.GetRelativePath(base, path)`.
fn relative_path(base: &Path, path: &Path) -> String {
    let base = full_path(base);
    let path = full_path(path);
    let base: Vec<Component> = base.components().collect();
    let target: Vec<Component> = path.components().collect();
    let common = base.iter().zip(&target).take_while(|(a, b)| same_component(a, b)).count();
    if common == 0 {
        return path.to_string_lossy().into_owned();
    }
    let mut relative = PathBuf::new();
    for _ in common..base.len() {
        relative.push("..");
    }
    for component in &target[common..] {
        relative.push(component);
    }
    if relative.as_os_str().is_empty() {
        return ".".into();
    }
    relative.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_folder_paths_are_relative_to_the_voicebank() {
        let dir = tempfile::tempdir().unwrap();
        let location = dir.path();
        std::fs::create_dir(location.join("model")).unwrap();
        std::fs::write(location.join("model").join("config.yaml"), "feature_type: world\ntable_path: ./kana.table\n").unwrap();
        std::fs::write(location.join("model").join("kana.table"), "").unwrap();
        std::fs::write(location.join("model").join("qst.hed"), "").unwrap();
        std::fs::write(location.join("other.table"), "").unwrap();

        let config = set_simple_enunu_config(location).unwrap();

        let expected_table = Path::new("model").join("kana.table");
        assert_eq!(config.table_path.as_deref(), Some(expected_table.to_str().unwrap()));
        assert_eq!(config.question_path.as_deref(), Some(Path::new("model").join("qst.hed").to_str().unwrap()));
        assert!(location.join(config.table_path.unwrap()).is_file());
    }

    #[test]
    fn finds_the_table_when_config_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let location = dir.path();
        std::fs::write(location.join("config.yaml"), "feature_type: world\n").unwrap();
        std::fs::write(location.join("kana.table"), "").unwrap();
        std::fs::write(location.join("qst.hed"), "").unwrap();

        let config = set_simple_enunu_config(location).unwrap();

        assert_eq!(config.table_path.as_deref(), Some("kana.table"));
        assert_eq!(config.question_path.as_deref(), Some("qst.hed"));
    }

    #[test]
    fn enuconfig_takes_precedence_and_names_the_type() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("enuconfig.yaml"), "table_path: a.table\nsample_rate: 48000\nframe_period: 5\n").unwrap();
        std::fs::write(dir.path().join("config.yaml"), "table_path: b.table\n").unwrap();

        let config = EnunuConfig::load(dir.path()).unwrap();

        assert_eq!(config.enunu_type, "ENUNU");
        assert_eq!(config.table_path, "a.table");
        assert_eq!(config.sample_rate, 48000);
        assert_eq!(config.frame_period, 5.0);
    }

    #[test]
    fn voicebank_without_any_config_is_simple_enunu_with_empty_paths() {
        let dir = tempfile::tempdir().unwrap();

        let config = EnunuConfig::load(dir.path()).unwrap();

        assert_eq!(config.enunu_type, "SimpleENUNU");
        assert_eq!(config.table_path, "");
    }

    #[test]
    fn extensions_accept_a_string_or_a_list() {
        let yaml = "extensions:\n  wav_synthesizer: synthe\n  ust_editor: [a.py, 1, ~]\n";

        let config = RawEnunuConfig::parse(yaml).unwrap().convert();

        assert_eq!(config.extensions.wav_synthesizer, vec!["synthe"]);
        assert_eq!(config.extensions.ust_editor, vec!["a.py", "1"]);
        assert!(config.uses_synthe());
    }

    #[test]
    fn synthe_is_matched_as_a_whole_entry() {
        let config = RawEnunuConfig::parse("extensions:\n  wav_synthesizer: [synthe.py]\n").unwrap().convert();

        assert!(!config.uses_synthe());
        assert!(RawEnunuConfig::parse("feature_type: melf0\n").unwrap().convert().uses_synthe());
    }

    #[test]
    fn style_formats_and_styles_are_read_from_loose_yaml() {
        let yaml = "extensions:\n  style_format:\n    emo:\n      format: '{0}_{1}'\n      index: [happy, sad]\n    broken:\n      index: [x]\n      other: 1\n  styles:\n    happy:\n      name: Happy\n      min: 0\n      max: '100'\n      default_value: x\n      flag: emo\n";

        let extensions = RawEnunuConfig::parse(yaml).unwrap().convert().extensions;

        assert_eq!(extensions.style_format.keys().collect::<Vec<_>>(), vec!["emo"]);
        assert_eq!(extensions.style_format["emo"].index, vec!["happy", "sad"]);
        let happy = &extensions.styles["happy"];
        assert_eq!((happy.name.as_str(), happy.min, happy.max, happy.default_value, happy.flag.as_str()), ("Happy", 0.0, 100.0, 0.0, "emo"));
    }
}
