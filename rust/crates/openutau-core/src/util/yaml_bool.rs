//! Booleans as YamlDotNet reads them into a `bool` property: `true|y|yes|on` and
//! `false|n|no|off` in any case, quoted or not. serde_yaml follows YAML 1.2 and knows only
//! `true` and `false`, so hand-written files the original loads would fail without this.

use serde::{Deserialize, Deserializer};
use serde_yaml::Value;

pub fn parse(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "y" | "yes" | "on" => Some(true),
        "false" | "n" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn from_value<E: serde::de::Error>(value: &Value) -> Result<bool, E> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::String(text) => parse(text).ok_or_else(|| E::custom(format!("\"{text}\" is not a boolean"))),
        Value::Tagged(tagged) => from_value(&tagged.value),
        other => Err(E::custom(format!("expected a boolean, got {other:?}"))),
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    from_value(&Value::deserialize(deserializer)?)
}

pub fn deserialize_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(None),
        value => from_value(&value).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Flags {
        #[serde(deserialize_with = "deserialize")]
        flag: bool,
        #[serde(default, deserialize_with = "deserialize_option")]
        maybe: Option<bool>,
    }

    #[test]
    fn yes_no_on_and_off_read_as_booleans_in_any_case() {
        let flags: Flags = serde_yaml::from_str("flag: Yes\nmaybe: OFF\n").unwrap();

        assert!(flags.flag);
        assert_eq!(flags.maybe, Some(false));
    }

    #[test]
    fn a_quoted_y_is_true_and_a_missing_optional_flag_is_none() {
        let flags: Flags = serde_yaml::from_str("flag: 'y'\n").unwrap();

        assert!(flags.flag);
        assert_eq!(flags.maybe, None);
    }

    #[test]
    fn other_text_is_not_a_boolean() {
        assert!(serde_yaml::from_str::<Flags>("flag: maybe\n").is_err());
    }
}
