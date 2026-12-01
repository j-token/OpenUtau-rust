//! `DiffSingerConfig.cs` (`DsConfig`) and the rhythmizer configs, read the way
//! `Yaml.DefaultDeserializer` reads them: underscored keys, unknown keys ignored, and scalars of
//! any YAML type accepted for string fields. The vocoder side is
//! `openutau_ml::vocoder_config::DsVocoderConfig`.

use anyhow::{anyhow, bail, Context};
use serde_yaml::{Mapping, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct DsConfig {
    pub phonemes: Option<String>,
    pub languages: Option<String>,
    pub acoustic: Option<String>,
    pub vocoder: Option<String>,
    pub speakers: Option<Vec<String>>,
    pub hidden_size: i32,
    pub use_key_shift_embed: bool,
    pub use_speed_embed: bool,
    pub use_energy_embed: bool,
    pub use_breathiness_embed: bool,
    pub use_voicing_embed: bool,
    pub use_tension_embed: bool,
    /// `augmentation_args.random_pitch_shifting.range`.
    pub random_pitch_shifting_range: Option<Vec<f32>>,
    pub use_continuous_acceleration: bool,
    pub use_lang_id: bool,
    pub use_shallow_diffusion: Option<bool>,
    pub use_variable_depth_value: Option<bool>,
    pub max_depth_value: f64,
    pub dur: Option<String>,
    pub dur_type: Option<String>,
    pub linguistic: Option<String>,
    pub pitch: Option<String>,
    pub variance: Option<String>,
    pub predict_dur: bool,
    pub predict_energy: bool,
    pub predict_breathiness: bool,
    pub predict_voicing: bool,
    pub predict_tension: bool,
    pub use_expr: bool,
    pub use_note_rest: bool,
    pub sample_rate: i32,
    pub hop_size: i32,
    pub win_size: i32,
    pub fft_size: i32,
    pub num_mel_bins: i32,
    pub mel_fmin: f64,
    pub mel_fmax: f64,
    pub mel_base: Option<String>,
    pub mel_scale: Option<String>,
}

impl Default for DsConfig {
    fn default() -> Self {
        DsConfig {
            phonemes: Some("phonemes.txt".into()),
            languages: None,
            acoustic: None,
            vocoder: None,
            speakers: None,
            hidden_size: 256,
            use_key_shift_embed: false,
            use_speed_embed: false,
            use_energy_embed: false,
            use_breathiness_embed: false,
            use_voicing_embed: false,
            use_tension_embed: false,
            random_pitch_shifting_range: None,
            use_continuous_acceleration: false,
            use_lang_id: false,
            use_shallow_diffusion: None,
            use_variable_depth_value: None,
            max_depth_value: 0.0,
            dur: None,
            dur_type: None,
            linguistic: None,
            pitch: None,
            variance: None,
            predict_dur: true,
            predict_energy: true,
            predict_breathiness: true,
            predict_voicing: false,
            predict_tension: false,
            use_expr: false,
            use_note_rest: false,
            sample_rate: 44100,
            hop_size: 512,
            win_size: 2048,
            fft_size: 2048,
            num_mel_bins: 128,
            mel_fmin: 40.0,
            mel_fmax: 16000.0,
            mel_base: Some("10".into()),
            mel_scale: Some("slaney".into()),
        }
    }
}

impl DsConfig {
    pub fn parse(text: &str) -> anyhow::Result<DsConfig> {
        let mut config = DsConfig::default();
        let Some(map) = root_mapping(text)? else {
            return Ok(config);
        };
        let fields = Fields(&map);
        fields.string("phonemes", &mut config.phonemes)?;
        fields.string("languages", &mut config.languages)?;
        fields.string("acoustic", &mut config.acoustic)?;
        fields.string("vocoder", &mut config.vocoder)?;
        fields.string_list("speakers", &mut config.speakers)?;
        fields.int("hidden_size", &mut config.hidden_size)?;
        fields.boolean("use_key_shift_embed", &mut config.use_key_shift_embed)?;
        fields.boolean("use_speed_embed", &mut config.use_speed_embed)?;
        fields.boolean("use_energy_embed", &mut config.use_energy_embed)?;
        fields.boolean("use_breathiness_embed", &mut config.use_breathiness_embed)?;
        fields.boolean("use_voicing_embed", &mut config.use_voicing_embed)?;
        fields.boolean("use_tension_embed", &mut config.use_tension_embed)?;
        config.random_pitch_shifting_range = random_pitch_shifting_range(&map)?;
        fields.boolean("use_continuous_acceleration", &mut config.use_continuous_acceleration)?;
        fields.boolean("use_lang_id", &mut config.use_lang_id)?;
        fields.optional_boolean("use_shallow_diffusion", &mut config.use_shallow_diffusion)?;
        fields.optional_boolean("use_variable_depth", &mut config.use_variable_depth_value)?;
        fields.float("max_depth", &mut config.max_depth_value)?;
        fields.string("dur", &mut config.dur)?;
        fields.string("dur_type", &mut config.dur_type)?;
        fields.string("linguistic", &mut config.linguistic)?;
        fields.string("pitch", &mut config.pitch)?;
        fields.string("variance", &mut config.variance)?;
        fields.boolean("predict_dur", &mut config.predict_dur)?;
        fields.boolean("predict_energy", &mut config.predict_energy)?;
        fields.boolean("predict_breathiness", &mut config.predict_breathiness)?;
        fields.boolean("predict_voicing", &mut config.predict_voicing)?;
        fields.boolean("predict_tension", &mut config.predict_tension)?;
        fields.boolean("use_expr", &mut config.use_expr)?;
        fields.boolean("use_note_rest", &mut config.use_note_rest)?;
        fields.int("sample_rate", &mut config.sample_rate)?;
        fields.int("hop_size", &mut config.hop_size)?;
        fields.int("win_size", &mut config.win_size)?;
        fields.int("fft_size", &mut config.fft_size)?;
        fields.int("num_mel_bins", &mut config.num_mel_bins)?;
        fields.float("mel_fmin", &mut config.mel_fmin)?;
        fields.float("mel_fmax", &mut config.mel_fmax)?;
        fields.string("mel_base", &mut config.mel_base)?;
        fields.string("mel_scale", &mut config.mel_scale)?;
        Ok(config)
    }

    /// `use_variable_depth`, falling back to its older name `use_shallow_diffusion`.
    pub fn use_variable_depth(&self) -> bool {
        self.use_variable_depth_value.or(self.use_shallow_diffusion).unwrap_or(false)
    }

    /// `max_depth` from 0 to 1: steps out of 1000 unless the models use continuous acceleration.
    pub fn max_depth(&self) -> f64 {
        if self.use_continuous_acceleration {
            self.max_depth_value
        } else {
            self.max_depth_value / 1000.0
        }
    }

    pub fn frame_ms(&self) -> f32 {
        frame_ms(self.hop_size, self.sample_rate)
    }

    pub fn mel_base(&self) -> &str {
        self.mel_base.as_deref().unwrap_or("")
    }

    pub fn mel_scale(&self) -> &str {
        self.mel_scale.as_deref().unwrap_or("")
    }
}

/// `1000f * hop_size / sample_rate`, in `float` like C#.
pub fn frame_ms(hop_size: i32, sample_rate: i32) -> f32 {
    1000f32 * hop_size as f32 / sample_rate as f32
}

/// `DsRhythmizerConfig`, the `vocoder.yaml` of a rhythmizer package.
#[derive(Clone, Debug, PartialEq)]
pub struct DsRhythmizerConfig {
    pub name: Option<String>,
    pub model: Option<String>,
    pub phonemes: Option<String>,
}

impl DsRhythmizerConfig {
    pub fn parse(text: &str) -> anyhow::Result<DsRhythmizerConfig> {
        let mut config = DsRhythmizerConfig {
            name: Some("rhythmizer".into()),
            model: Some("model.onnx".into()),
            phonemes: Some("phonemes.txt".into()),
        };
        if let Some(map) = root_mapping(text)? {
            let fields = Fields(&map);
            fields.string("name", &mut config.name)?;
            fields.string("model", &mut config.model)?;
            fields.string("phonemes", &mut config.phonemes)?;
        }
        Ok(config)
    }
}

/// `DsRhythmizerYaml.rhythmizer` of a voicebank's `dsrhythmizer.yaml`.
pub fn parse_rhythmizer_name(text: &str, default_name: &str) -> anyhow::Result<Option<String>> {
    let mut name = Some(default_name.to_string());
    if let Some(map) = root_mapping(text)? {
        Fields(&map).string("rhythmizer", &mut name)?;
    }
    Ok(name)
}

/// An empty document deserializes to the defaults, as in YamlDotNet.
fn root_mapping(text: &str) -> anyhow::Result<Option<Mapping>> {
    let value: Value = serde_yaml::from_str(text)?;
    match value {
        Value::Null => Ok(None),
        Value::Mapping(map) => Ok(Some(map)),
        Value::Tagged(tagged) => match tagged.value {
            Value::Mapping(map) => Ok(Some(map)),
            _ => bail!("Expected a mapping at the document root."),
        },
        _ => bail!("Expected a mapping at the document root."),
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Tagged(tagged) => scalar_text(&tagged.value),
        _ => None,
    }
}

/// YamlDotNet's YAML 1.1 booleans.
fn parse_bool(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "y" | "yes" | "on" => Some(true),
        "false" | "n" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Typed reads of a mapping; a missing key keeps the default, a null clears an optional field.
struct Fields<'a>(&'a Mapping);

impl Fields<'_> {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(Value::String(key.into()))
    }

    fn string(&self, key: &str, target: &mut Option<String>) -> anyhow::Result<()> {
        match self.get(key) {
            None => {}
            Some(Value::Null) => *target = None,
            Some(value) => *target = Some(scalar_text(value).ok_or_else(|| anyhow!("\"{key}\" must be a scalar."))?),
        }
        Ok(())
    }

    fn string_list(&self, key: &str, target: &mut Option<Vec<String>>) -> anyhow::Result<()> {
        match self.get(key) {
            None => {}
            Some(Value::Null) => *target = None,
            Some(Value::Sequence(items)) => {
                *target = Some(
                    items
                        .iter()
                        .map(|item| scalar_text(item).ok_or_else(|| anyhow!("\"{key}\" must be a list of scalars.")))
                        .collect::<anyhow::Result<_>>()?,
                );
            }
            Some(_) => bail!("\"{key}\" must be a list."),
        }
        Ok(())
    }

    fn scalar(&self, key: &str) -> anyhow::Result<Option<String>> {
        match self.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => scalar_text(value).map(Some).ok_or_else(|| anyhow!("\"{key}\" must be a scalar.")),
        }
    }

    fn boolean(&self, key: &str, target: &mut bool) -> anyhow::Result<()> {
        if let Some(text) = self.scalar(key)? {
            *target = parse_bool(&text).ok_or_else(|| anyhow!("\"{key}\" is not a boolean: {text}"))?;
        }
        Ok(())
    }

    fn optional_boolean(&self, key: &str, target: &mut Option<bool>) -> anyhow::Result<()> {
        match self.get(key) {
            None => {}
            Some(Value::Null) => *target = None,
            Some(_) => {
                let mut value = false;
                self.boolean(key, &mut value)?;
                *target = Some(value);
            }
        }
        Ok(())
    }

    fn int(&self, key: &str, target: &mut i32) -> anyhow::Result<()> {
        if let Some(text) = self.scalar(key)? {
            *target = text.trim().parse().with_context(|| format!("\"{key}\" is not an integer: {text}"))?;
        }
        Ok(())
    }

    fn float(&self, key: &str, target: &mut f64) -> anyhow::Result<()> {
        if let Some(text) = self.scalar(key)? {
            *target = text.trim().parse().with_context(|| format!("\"{key}\" is not a number: {text}"))?;
        }
        Ok(())
    }
}

fn random_pitch_shifting_range(map: &Mapping) -> anyhow::Result<Option<Vec<f32>>> {
    let shifting = map
        .get(Value::String("augmentation_args".into()))
        .and_then(|args| args.get("random_pitch_shifting"))
        .and_then(|shifting| shifting.get("range"));
    let Some(Value::Sequence(items)) = shifting else {
        return Ok(None);
    };
    items
        .iter()
        .map(|item| {
            let text = scalar_text(item).ok_or_else(|| anyhow!("\"range\" must be a list of numbers."))?;
            text.trim().parse::<f32>().with_context(|| format!("\"range\" is not a number: {text}"))
        })
        .collect::<anyhow::Result<Vec<f32>>>()
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_keep_the_csharp_defaults() {
        let config = DsConfig::parse("acoustic: acoustic.onnx\n").unwrap();

        assert_eq!(config.acoustic.as_deref(), Some("acoustic.onnx"));
        assert_eq!(config.phonemes.as_deref(), Some("phonemes.txt"));
        assert_eq!(config.hidden_size, 256);
        assert!(config.predict_dur);
        assert!(!config.predict_voicing);
        assert_eq!(config.mel_base(), "10");
    }

    #[test]
    fn underscored_keys_and_numeric_strings_are_read() {
        let text = "hidden_size: 384\nuse_key_shift_embed: true\nmel_base: e\nspeakers: [a/b, c]\n\
                    augmentation_args:\n  random_pitch_shifting:\n    range: [-5., 5.]\nunknown_key: 1\n";

        let config = DsConfig::parse(text).unwrap();

        assert_eq!(config.hidden_size, 384);
        assert!(config.use_key_shift_embed);
        assert_eq!(config.mel_base(), "e");
        assert_eq!(config.speakers, Some(vec!["a/b".to_string(), "c".to_string()]));
        assert_eq!(config.random_pitch_shifting_range, Some(vec![-5.0, 5.0]));
    }

    #[test]
    fn a_numeric_mel_base_reads_as_text() {
        assert_eq!(DsConfig::parse("mel_base: 10\n").unwrap().mel_base(), "10");
    }

    #[test]
    fn variable_depth_falls_back_to_the_shallow_diffusion_key() {
        let shallow = DsConfig::parse("use_shallow_diffusion: true\nmax_depth: 400\n").unwrap();
        let both = DsConfig::parse("use_shallow_diffusion: true\nuse_variable_depth: false\n").unwrap();
        let continuous = DsConfig::parse("use_continuous_acceleration: true\nmax_depth: 0.4\n").unwrap();

        assert!(shallow.use_variable_depth());
        assert_eq!(shallow.max_depth(), 0.4);
        assert!(!both.use_variable_depth());
        assert_eq!(continuous.max_depth(), 0.4);
    }

    #[test]
    fn a_malformed_integer_fails_like_yamldotnet() {
        assert!(DsConfig::parse("hidden_size: big\n").is_err());
    }

    #[test]
    fn frame_ms_is_computed_in_single_precision() {
        assert_eq!(DsConfig::default().frame_ms() as f64, 11.609977722167969);
    }
}
