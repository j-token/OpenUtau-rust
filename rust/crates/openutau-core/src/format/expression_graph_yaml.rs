//! How the original writes expression graphs: YamlDotNet with `UGraphNodeYamlConverter`, which stores each
//! node as one flat flow mapping of text values. The project keeps its graphs as a raw YAML value, so this
//! writes that value; the `openutau-expression-graph` crate interprets it.

use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_yaml::{Mapping, Value};

use super::yaml_writer::{escape_double, Flow, Verbatim};

/// The project's `expression_graphs` list.
pub struct ExpressionGraphsYaml<'a>(pub &'a Value);

/// One `UExpressionGraph` mapping.
pub struct ExpressionGraphYaml<'a>(pub &'a Value);

struct NodesYaml<'a>(&'a [Value]);
struct LinksYaml<'a>(&'a [Value]);
struct NodeYaml<'a>(&'a Mapping);

impl Serialize for ExpressionGraphsYaml<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Value::Sequence(graphs) = self.0 else {
            return self.0.serialize(serializer);
        };
        let mut seq = serializer.serialize_seq(Some(graphs.len()))?;
        for graph in graphs {
            seq.serialize_element(&ExpressionGraphYaml(graph))?;
        }
        seq.end()
    }
}

impl Serialize for ExpressionGraphYaml<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Value::Mapping(fields) = self.0 else {
            return self.0.serialize(serializer);
        };
        let mut map = serializer.serialize_map(Some(fields.len()))?;
        for (key, value) in fields {
            match (key.as_str(), value) {
                (Some("nodes"), Value::Sequence(nodes)) => map.serialize_entry(key, &NodesYaml(nodes))?,
                (Some("links"), Value::Sequence(links)) => map.serialize_entry(key, &LinksYaml(links))?,
                _ => map.serialize_entry(key, value)?,
            }
        }
        map.end()
    }
}

impl Serialize for NodesYaml<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for node in self.0 {
            match node {
                Value::Mapping(fields) => seq.serialize_element(&Flow(NodeYaml(fields)))?,
                other => seq.serialize_element(other)?,
            }
        }
        seq.end()
    }
}

impl Serialize for LinksYaml<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for link in self.0 {
            seq.serialize_element(&Flow(link))?;
        }
        seq.end()
    }
}

impl Serialize for NodeYaml<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        // The converter skips values that aren't scalars when reading, so they never reach a save.
        for (key, value) in self.0 {
            if let (Some(key), Some(text)) = (scalar_text(key), scalar_text(value)) {
                map.serialize_entry(&key, &Verbatim(&node_scalar(&text)))?;
            }
        }
        map.end()
    }
}

/// The text of a scalar as the converter reads it. A parsed YAML value has lost the original text of
/// numbers, so they are written back the way .NET formats them.
pub fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(if *flag { "true" } else { "false" }.to_string()),
        Value::Null => Some("null".to_string()),
        Value::Number(number) => Some(match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(int), _, _) => int.to_string(),
            (_, Some(uint), _) => uint.to_string(),
            (_, _, Some(float)) => format_number(float),
            _ => number.to_string(),
        }),
        Value::Sequence(_) | Value::Mapping(_) | Value::Tagged(_) => None,
    }
}

// Node values are written from floats (`float.ToString`), so a number that reads back the same as a float
// keeps the float's text.
fn format_number(value: f64) -> String {
    let single = format_single(value as f32);
    if single.parse::<f64>().ok() == Some(value) {
        single
    } else {
        format_double(value)
    }
}

/// `float.ToString(CultureInfo.InvariantCulture)`: the shortest round-trip digits, in E notation when the
/// exponent is below -5 or past the digits shown (at least 9).
pub fn format_single(value: f32) -> String {
    if !value.is_finite() || value == 0.0 {
        return format_special(value as f64);
    }
    format_general(&format!("{value:e}"), 9)
}

/// `double.ToString(CultureInfo.InvariantCulture)`, with at least 15 digits before E notation.
pub fn format_double(value: f64) -> String {
    if !value.is_finite() || value == 0.0 {
        return format_special(value);
    }
    format_general(&format!("{value:e}"), 15)
}

fn format_special(value: f64) -> String {
    let text = if value.is_nan() {
        "NaN"
    } else if value == f64::INFINITY {
        "Infinity"
    } else if value == f64::NEG_INFINITY {
        "-Infinity"
    } else if value.is_sign_negative() {
        "-0"
    } else {
        "0"
    };
    text.to_string()
}

// `scientific` is Rust's shortest `{:e}` form, e.g. "-1.25e-7".
fn format_general(scientific: &str, min_digits: usize) -> String {
    let (negative, body) = match scientific.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, scientific),
    };
    let (mantissa, exponent) = body.split_once('e').unwrap_or((body, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let scale = exponent + 1;
    let max_digits = digits.len().max(min_digits) as i32;

    let mut out = String::from(if negative { "-" } else { "" });
    if scale > max_digits || scale < -3 {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let sign = if exponent < 0 { '-' } else { '+' };
        out.push_str(&format!("E{sign}{:02}", exponent.abs()));
    } else if scale <= 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-scale) as usize));
        out.push_str(&digits);
    } else if scale as usize >= digits.len() {
        out.push_str(&digits);
        out.push_str(&"0".repeat(scale as usize - digits.len()));
    } else {
        out.push_str(&digits[..scale as usize]);
        out.push('.');
        out.push_str(&digits[scale as usize..]);
    }
    out
}

/// `UGraphNodeYamlConverter.PlainOrQuoted`: plain only when the text can't start a YAML indicator (numbers
/// and identifiers), else double-quoted.
pub fn node_scalar(text: &str) -> String {
    let is_plain_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-');
    let mut chars = text.chars();
    let first_is_alphanumeric = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    let second_is_alphanumeric = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    let plain = !text.is_empty() && text.chars().all(is_plain_char) && (first_is_alphanumeric || second_is_alphanumeric);
    if plain {
        text.to_string()
    } else {
        format!("\"{}\"", escape_double(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::yaml_writer;

    #[test]
    fn floats_format_like_dotnet() {
        assert_eq!(format_single(80.5), "80.5");
        assert_eq!(format_single(40.0), "40");
        assert_eq!(format_single(-60.0), "-60");
        assert_eq!(format_single(0.1), "0.1");
        assert_eq!(format_single(0.0001), "0.0001");
        assert_eq!(format_single(0.00001), "1E-05");
        assert_eq!(format_single(1e9), "1E+09");
        assert_eq!(format_single(123456789.0), "123456790");
        assert_eq!(format_single(-0.0), "-0");
        assert_eq!(format_single(f32::NEG_INFINITY), "-Infinity");
        assert_eq!(format_double(1e15), "1E+15");
        assert_eq!(format_double(0.1234567891), "0.1234567891");
    }

    #[test]
    fn node_values_are_plain_only_for_numbers_and_identifiers() {
        assert_eq!(node_scalar("curve_input"), "curve_input");
        assert_eq!(node_scalar("-20"), "-20");
        assert_eq!(node_scalar("true"), "true");
        assert_eq!(node_scalar("-.5"), "\"-.5\"");
        assert_eq!(node_scalar("a: b"), "\"a: b\"");
        assert_eq!(node_scalar(""), "\"\"");
    }

    #[test]
    fn graphs_are_written_like_yamldotnet() {
        let yaml = "- id: g\n  name: G\n  renderer: TEST\n  nodes:\n  - {id: 1, type: curve_input, abbr: pwr, x: 40, y: 80.5}\n  - {id: 4, type: future_node, label: \"a: b\", empty: \"\", x: 0, y: 0}\n  links:\n  - {from: 1, to: 2, to_port: value}\n- id: empty\n  nodes: []\n  links: []\n";
        let value: Value = serde_yaml::from_str(yaml).unwrap();

        let written = yaml_writer::to_string(&ExpressionGraphsYaml(&value)).unwrap();

        assert_eq!(written, yaml);
    }
}
