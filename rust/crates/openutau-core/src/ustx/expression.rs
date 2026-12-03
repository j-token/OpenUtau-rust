use serde::{Deserialize, Serialize};

use super::abbr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum UExpressionType {
    #[default]
    Numerical,
    Options,
    Curve,
    /// A curve with no value over some stretches; only expression graphs read it.
    MaskedCurve,
}

/// Specification of an expression managed by projects and tracks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UExpressionDescriptor {
    pub name: String,
    pub abbr: String,
    #[serde(rename = "type")]
    pub kind: UExpressionType,
    pub min: f32,
    pub max: f32,
    pub default_value: f32,
    #[serde(rename = "_custom_default_value", skip_serializing_if = "Option::is_none")]
    pub custom_default_value_override: Option<f32>,
    #[serde(deserialize_with = "crate::util::yaml_bool::deserialize")]
    pub is_flag: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(deserialize_with = "crate::util::yaml_bool::deserialize")]
    pub skip_output_if_default: bool,
}

impl PartialEq for UExpressionDescriptor {
    fn eq(&self, other: &Self) -> bool {
        let empty: &[String] = &[];
        self.name == other.name
            && self.abbr == other.abbr
            && self.kind == other.kind
            && self.min == other.min
            && self.max == other.max
            && self.default_value == other.default_value
            && self.custom_default_value() == other.custom_default_value()
            && self.is_flag == other.is_flag
            && self.flag == other.flag
            && self.options.as_deref().unwrap_or(empty) == other.options.as_deref().unwrap_or(empty)
            && self.skip_output_if_default == other.skip_output_if_default
    }
}

impl UExpressionDescriptor {
    pub fn numerical(name: &str, abbr: &str, min: f32, max: f32, default_value: f32) -> Self {
        Self::numerical_with_flag(name, abbr, min, max, default_value, "")
    }

    pub fn numerical_with_flag(name: &str, abbr: &str, min: f32, max: f32, default_value: f32, flag: &str) -> Self {
        let default_value = default_value.clamp(min, max);
        UExpressionDescriptor {
            name: name.to_string(),
            abbr: abbr.to_lowercase(),
            kind: UExpressionType::Numerical,
            min,
            max,
            default_value,
            custom_default_value_override: None,
            is_flag: !flag.is_empty(),
            flag: Some(flag.to_string()),
            options: None,
            skip_output_if_default: false,
        }
    }

    pub fn curve(name: &str, abbr: &str, min: f32, max: f32, default_value: f32) -> Self {
        UExpressionDescriptor { kind: UExpressionType::Curve, ..Self::numerical(name, abbr, min, max, default_value) }
    }

    pub fn masked_curve(name: &str, abbr: &str, min: f32, max: f32, default_value: f32) -> Self {
        UExpressionDescriptor { kind: UExpressionType::MaskedCurve, ..Self::numerical(name, abbr, min, max, default_value) }
    }

    pub fn options(name: &str, abbr: &str, is_flag: bool, options: &[&str]) -> Self {
        UExpressionDescriptor {
            name: name.to_string(),
            abbr: abbr.to_lowercase(),
            kind: UExpressionType::Options,
            min: 0.0,
            max: options.len() as f32 - 1.0,
            default_value: 0.0,
            custom_default_value_override: None,
            is_flag,
            flag: None,
            options: Some(options.iter().map(|s| s.to_string()).collect()),
            skip_output_if_default: false,
        }
    }

    pub fn custom_default_value(&self) -> f32 {
        self.custom_default_value_override.unwrap_or(self.default_value)
    }

    pub fn set_custom_default_value(&mut self, value: f32) {
        self.custom_default_value_override = if value == self.default_value { None } else { Some(value) };
    }

    pub fn flag(&self) -> &str {
        self.flag.as_deref().unwrap_or("")
    }

    pub fn option_list(&self) -> &[String] {
        self.options.as_deref().unwrap_or(&[])
    }

    /// Value clamped as `UExpression.value`'s setter does; voice color is never clamped.
    pub fn clamp_value(&self, value: f32) -> f32 {
        if self.abbr == abbr::CLR {
            value
        } else {
            value.max(self.min).min(self.max)
        }
    }

    pub fn create(&self) -> UExpression {
        UExpression { index: None, abbr: self.abbr.clone(), value: self.default_value }
    }
}

impl std::fmt::Display for UExpressionDescriptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.abbr.to_uppercase(), self.name)
    }
}

/// A value for a phoneme. The descriptor is resolved through the track when needed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UExpression {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<i32>,
    pub abbr: String,
    pub value: f32,
}

impl UExpression {
    pub fn new(descriptor: &UExpressionDescriptor, index: Option<i32>, value: f32) -> Self {
        UExpression { index, abbr: descriptor.abbr.clone(), value: descriptor.clamp_value(value) }
    }
}
