//! enuconfig.yaml as ENUNU X reads it, and enunux.yaml with its phoneme redirections.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use regex::Regex;
use serde::Deserialize;

use crate::utils::read_text;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EnunuDurationConfig {
    pub checkpoint: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EnunuTimelagConfig {
    pub checkpoint: Option<String>,
    pub allowed_range: Option<Vec<i32>>,
    pub allowed_range_rest: Option<Vec<i32>>,
}

/// The fields of enuconfig.yaml, named as YamlDotNet's underscored naming convention reads them.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EnunuOnnxModelConfig {
    pub table_path: Option<String>,
    pub question_path: Option<String>,
    pub sample_rate: i32,
    pub frame_period: f64,
    pub model_dir: Option<String>,
    pub stats_dir: Option<String>,
    pub duration: Option<EnunuDurationConfig>,
    pub timelag: Option<EnunuTimelagConfig>,
}

impl EnunuOnnxModelConfig {
    pub fn load(path: &Path, encoding: &'static encoding_rs::Encoding) -> anyhow::Result<Self> {
        let config: Option<Self> = serde_yaml::from_str(&read_text(path, encoding)?)?;
        config.context("Object reference not set to an instance of an object.")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RedirectionData {
    pub from: Option<Vec<String>>,
    pub to: Option<String>,
}

/// enunux.yaml: ENUNU X settings.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EnunuOnnxConfig {
    pub redirections: Option<Vec<RedirectionData>>,
}

impl EnunuOnnxConfig {
    pub fn load(path: &Path, encoding: &'static encoding_rs::Encoding) -> anyhow::Result<Self> {
        let config: Option<Self> = serde_yaml::from_str(&read_text(path, encoding)?)?;
        config.context("Object reference not set to an instance of an object.")
    }
}

/// Replaces runs of phonemes: each redirection maps a sequence of phonemes to one phoneme, and the
/// phonemes it swallows become empty. Longer sequences are tried first.
#[derive(Default)]
pub struct RedirectionDict {
    regex: Option<Regex>,
    replacements: HashMap<String, String>,
}

impl RedirectionDict {
    pub fn new(redirections: &[RedirectionData]) -> anyhow::Result<Self> {
        if redirections.is_empty() {
            return Ok(Self::default());
        }
        let null_reference = || anyhow::anyhow!("Object reference not set to an instance of an object.");
        let mut sorted: Vec<&RedirectionData> = redirections.iter().collect();
        sorted.sort_by_key(|r| std::cmp::Reverse(r.from.as_ref().map_or(0, Vec::len)));
        let mut replacements = HashMap::new();
        let mut keys = Vec::new();
        for redirection in sorted {
            let from = redirection.from.as_ref().ok_or_else(null_reference)?;
            anyhow::ensure!(!from.is_empty(), "Count cannot be less than zero.");
            let key = from.join("\n");
            let to = redirection.to.clone().unwrap_or_default();
            replacements.insert(key.clone(), to + &"\n".repeat(from.len() - 1));
            keys.push(regex::escape(&key));
        }
        Ok(Self { regex: Some(Regex::new(&format!("({})", keys.join("|")))?), replacements })
    }

    pub fn process(&self, symbols: &[String]) -> Vec<String> {
        let Some(regex) = &self.regex else {
            return symbols.to_vec();
        };
        let input = symbols.join("\n");
        let output = regex.replace_all(&input, |captures: &regex::Captures| self.replacements[&captures[0]].clone());
        output.split('\n').map(String::from).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    fn redirection(from: &[&str], to: &str) -> RedirectionData {
        RedirectionData { from: Some(strings(from)), to: Some(to.into()) }
    }

    #[test]
    fn redirections_merge_phoneme_runs_and_keep_the_count() {
        let dict = RedirectionDict::new(&[redirection(&["k"], "g"), redirection(&["k", "y"], "ky")]).unwrap();

        let output = dict.process(&strings(&["sil", "k", "y", "a", "k", "a"]));

        assert_eq!(output, strings(&["sil", "ky", "", "a", "g", "a"]));
    }

    #[test]
    fn without_redirections_symbols_pass_through() {
        let dict = RedirectionDict::new(&[]).unwrap();

        assert_eq!(dict.process(&strings(&["a", "b"])), strings(&["a", "b"]));
    }

    #[test]
    fn redirections_match_inside_phoneme_names_like_csharp() {
        let dict = RedirectionDict::new(&[redirection(&["a"], "o")]).unwrap();

        assert_eq!(dict.process(&strings(&["pau", "a"])), strings(&["pou", "o"]));
    }

    #[test]
    fn enunux_yaml_reads_redirections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("enunux.yaml");
        std::fs::write(&path, "redirections:\n  - from: [k, y]\n    to: ky\n").unwrap();

        let config = EnunuOnnxConfig::load(&path, encoding_rs::UTF_8).unwrap();

        assert_eq!(config.redirections.unwrap()[0].to.as_deref(), Some("ky"));
    }

    #[test]
    fn enuconfig_reads_model_folders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("enuconfig.yaml");
        std::fs::write(&path, "question_path: hed/qst.hed\nmodel_dir: model\nstats_dir: stats\nduration:\n  checkpoint: best.pth\ntimelag:\n  allowed_range: [-20, 20]\n").unwrap();

        let config = EnunuOnnxModelConfig::load(&path, encoding_rs::UTF_8).unwrap();

        assert_eq!(config.model_dir.as_deref(), Some("model"));
        assert_eq!(config.duration.unwrap().checkpoint.as_deref(), Some("best.pth"));
        assert_eq!(config.timelag.unwrap().allowed_range, Some(vec![-20, 20]));
    }
}
