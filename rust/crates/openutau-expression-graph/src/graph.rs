use std::fmt;

use indexmap::IndexMap;
use openutau_core::format::expression_graph_yaml::{format_single, scalar_text};
use openutau_core::ustx::UProject;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_yaml::Value;

/// A node graph that derives renderer expressions from the curves the user edits.
/// Stored in the project library; a track uses the default graph of its renderer or its own override.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UExpressionGraph {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The renderer this graph targets, as in `URenderSettings::renderer`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// Where pitch is drawn in the piano roll and where Load rendered pitch writes: PITD (the default) or the
    /// pitch override, PITO.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred_pitch_curve: Option<String>,
    pub nodes: Vec<UGraphNode>,
    pub links: Vec<UGraphLink>,
}

/// A node, stored as one flat mapping: id, type, the type's parameters, then its canvas position.
/// Parameters are kept as text, so nodes of types this version doesn't know survive a save.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UGraphNode {
    pub id: i32,
    pub kind: Option<String>,
    pub parameters: IndexMap<String, String>,
    pub x: f32,
    pub y: f32,
}

/// A link from a node's output to a named input port of another node.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UGraphLink {
    pub from: i32,
    /// The output port of `from`; `None` for its only output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_port: Option<String>,
    pub to: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_port: Option<String>,
}

const ID: &str = "id";
const TYPE: &str = "type";
const X: &str = "x";
const Y: &str = "y";

impl UGraphNode {
    pub fn new(id: i32, kind: &str) -> Self {
        UGraphNode { id, kind: Some(kind.to_string()), ..Default::default() }
    }

    pub fn get_string(&self, key: &str) -> Option<&str> {
        self.parameters.get(key).map(String::as_str)
    }

    pub fn try_get_float(&self, key: &str) -> Option<f32> {
        self.parameters.get(key).and_then(|text| parse_float(text))
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.parameters.insert(key.to_string(), value.to_string());
    }

    pub fn set_float(&mut self, key: &str, value: f32) {
        self.set(key, &format_single(value));
    }

    pub(crate) fn is_reserved_key(key: &str) -> bool {
        matches!(key, ID | TYPE | X | Y)
    }
}

impl Serialize for UGraphNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry(ID, &self.id.to_string())?;
        map.serialize_entry(TYPE, self.kind.as_deref().unwrap_or(""))?;
        for (key, value) in self.parameters.iter().filter(|(key, _)| !Self::is_reserved_key(key)) {
            map.serialize_entry(key, value)?;
        }
        map.serialize_entry(X, &format_single(self.x))?;
        map.serialize_entry(Y, &format_single(self.y))?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for UGraphNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(NodeVisitor)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = UGraphNode;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an expression graph node mapping")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<UGraphNode, A::Error> {
        let mut node = UGraphNode::default();
        while let Some((key, value)) = access.next_entry::<Value, Value>()? {
            // Not a scalar value: skipped rather than failing the whole document, as the original does.
            let (Some(key), Some(value)) = (scalar_text(&key), scalar_text(&value)) else {
                continue;
            };
            match key.as_str() {
                ID => node.id = parse_int(&value).unwrap_or(0),
                TYPE => node.kind = Some(value),
                X => node.x = parse_float(&value).unwrap_or(0.0),
                Y => node.y = parse_float(&value).unwrap_or(0.0),
                _ => {
                    node.parameters.insert(key, value);
                }
            }
        }
        Ok(node)
    }
}

fn trim_dotnet_white(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, '\t'..='\r' | ' '))
}

/// `float.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture)`.
pub fn parse_float(text: &str) -> Option<f32> {
    let trimmed = trim_dotnet_white(text);
    let (negative, unsigned) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if unsigned.eq_ignore_ascii_case("Infinity") || unsigned == "∞" {
        return Some(if negative { f32::NEG_INFINITY } else { f32::INFINITY });
    }
    if unsigned.eq_ignore_ascii_case("NaN") {
        return Some(f32::NAN);
    }
    // Rust also reads "inf" and "nan", which .NET doesn't.
    let numeric = unsigned.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if !numeric {
        return None;
    }
    trimmed.parse().ok()
}

/// `int.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture)`.
pub fn parse_int(text: &str) -> Option<i32> {
    trim_dotnet_white(text).parse().ok()
}

/// The project's graph library. A library that doesn't read as graphs is logged and treated as empty.
pub fn project_graphs(project: &UProject) -> Vec<UExpressionGraph> {
    let Some(value) = &project.expression_graphs else {
        return Vec::new();
    };
    match serde_yaml::from_value(value.clone()) {
        Ok(graphs) => graphs,
        Err(error) => {
            log::warn!("Expression graphs can't be read: {error}");
            Vec::new()
        }
    }
}

/// The value `UProject::expression_graphs` stores for a library.
pub fn graphs_to_value(graphs: &[UExpressionGraph]) -> Value {
    serde_yaml::to_value(graphs).expect("expression graphs always convert to YAML values")
}
