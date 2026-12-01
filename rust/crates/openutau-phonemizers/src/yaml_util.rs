//! Lenient YAML reading that matches how YamlDotNet fills string properties.
//!
//! YamlDotNet turns any scalar (`1`, `true`, `a`) into a string property, while serde would reject
//! non-string scalars, so documents are walked as `serde_yaml::Value`.

use serde_yaml::Value;

pub fn parse(text: &str) -> anyhow::Result<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_yaml::from_str(text)?)
}

/// A scalar as YamlDotNet would read it into a `string`; `None` for null and non-scalars.
pub fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Value::Tagged(tagged) => scalar(&tagged.value),
        _ => None,
    }
}

/// Looks up a mapping key, case-sensitively like YamlDotNet's underscored naming convention.
pub fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_mapping()?.iter().find(|(k, _)| scalar(k).as_deref() == Some(key)).map(|(_, v)| v)
}

pub fn get_str(value: &Value, key: &str) -> Option<String> {
    get(value, key).and_then(scalar)
}

pub fn get_f64(value: &Value, key: &str) -> Option<f64> {
    match get(value, key)? {
        Value::Number(n) => n.as_f64(),
        other => scalar(other)?.trim().parse().ok(),
    }
}

pub fn get_bool(value: &Value, key: &str) -> Option<bool> {
    match get(value, key)? {
        Value::Bool(b) => Some(*b),
        other => match scalar(other)?.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
    }
}

pub fn get_seq<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    get(value, key).and_then(Value::as_sequence).map(Vec::as_slice).unwrap_or(&[])
}

/// A sequence of scalars; a single scalar becomes a one-element list.
pub fn string_list(value: &Value) -> Vec<String> {
    match value {
        Value::Sequence(items) => items.iter().map(|v| scalar(v).unwrap_or_else(|| "null".to_string())).collect(),
        other => scalar(other).into_iter().collect(),
    }
}
