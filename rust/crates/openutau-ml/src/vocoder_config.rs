//! A vocoder package's `vocoder.yaml` (C# `DiffSinger/DiffSingerVocoder.cs` `DsVocoderConfig`),
//! shared by DiffSinger, Hifisampler and Worldline-R2.

use std::path::Path;

use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct DsVocoderConfig {
    pub name: String,
    pub model: String,
    pub sample_rate: i32,
    pub hop_size: i32,
    pub win_size: i32,
    pub fft_size: i32,
    pub num_mel_bins: i32,
    pub mel_fmin: f64,
    pub mel_fmax: f64,
    /// "10" or "e".
    #[serde(deserialize_with = "scalar_string")]
    pub mel_base: String,
    /// "slaney" or "htk".
    pub mel_scale: String,
    #[serde(deserialize_with = "openutau_core::util::yaml_bool::deserialize")]
    pub pitch_controllable: bool,
}

/// YamlDotNet reads any scalar into a string field, so `mel_base: 10` is "10".
pub(crate) fn scalar_string<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    match serde_yaml::Value::deserialize(deserializer)? {
        serde_yaml::Value::String(s) => Ok(s),
        serde_yaml::Value::Number(n) => Ok(n.to_string()),
        serde_yaml::Value::Bool(b) => Ok(if b { "true" } else { "false" }.to_string()),
        other => Err(serde::de::Error::custom(format!("expected a scalar, got {other:?}"))),
    }
}

impl DsVocoderConfig {
    /// Larger values are taken for models that are not vocoders (e.g. an acoustic model passed
    /// off as one). Deliberately not configurable.
    pub const MAX_MEL_BINS: i32 = 255;

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        Ok(serde_yaml::from_str(&std::fs::read_to_string(path)?)?)
    }
    pub fn frame_ms(&self) -> f32 {
        1000.0 * self.hop_size as f32 / self.sample_rate as f32
    }
}

impl Default for DsVocoderConfig {
    fn default() -> Self {
        Self {
            name: "vocoder".into(),
            model: "model.onnx".into(),
            sample_rate: 44100,
            hop_size: 512,
            win_size: 2048,
            fft_size: 2048,
            num_mel_bins: 128,
            mel_fmin: 40.0,
            mel_fmax: 16000.0,
            mel_base: "10".into(),
            mel_scale: "slaney".into(),
            pitch_controllable: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_take_the_defaults() {
        let config: DsVocoderConfig = serde_yaml::from_str("name: pc_nsf_hifigan\nmel_base: e\nmodel: pc_nsf_hifigan.onnx\n").unwrap();

        assert_eq!(config.name, "pc_nsf_hifigan");
        assert_eq!(config.model, "pc_nsf_hifigan.onnx");
        assert_eq!(config.mel_base, "e");
        assert_eq!(config.num_mel_bins, 128);
        assert_eq!(config.hop_size, 512);
        assert_eq!(config.mel_scale, "slaney");
        assert!((config.frame_ms() - 11.609977).abs() < 1e-5);
    }

    #[test]
    fn an_unquoted_mel_base_is_text() {
        let config: DsVocoderConfig = serde_yaml::from_str("mel_base: 10\n").unwrap();

        assert_eq!(config.mel_base, "10");
    }
}
