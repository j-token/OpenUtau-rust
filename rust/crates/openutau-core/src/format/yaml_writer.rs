//! A serde serializer that writes YAML the way the original YamlDotNet setup does:
//! block style, sequences not indented under their key, nulls omitted, flow style
//! for a few small structs, and quotes only where a plain scalar would be misread.

use serde::ser::{self, Serialize};

const FLOW_STRUCTS: [&str; 5] = ["PitchPoint", "UVibrato", "UExpression", "UGraphLink", "UMaskedRun"];

const VERBATIM: &str = "$openutau::yaml_writer::Verbatim";
const FLOW: &str = "$openutau::yaml_writer::Flow";

/// A scalar written exactly as given, for types whose YamlDotNet converter picks its own quoting.
/// Other serializers see the plain string.
pub struct Verbatim<'a>(pub &'a str);

impl Serialize for Verbatim<'_> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(VERBATIM, self.0)
    }
}

/// A mapping or sequence written in flow style, for values without a struct name to list in `FLOW_STRUCTS`.
pub struct Flow<T>(pub T);

impl<T: Serialize> Serialize for Flow<T> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(FLOW, &self.0)
    }
}

#[derive(Debug, Clone)]
enum Node {
    Null,
    Scalar(String),
    Seq(Vec<Node>, bool),
    Map(Vec<(String, Node)>, bool),
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl ser::Error for Error {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Error(msg.to_string())
    }
}

pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, Error> {
    let node = value.serialize(NodeSerializer)?;
    let mut out = String::new();
    match &node {
        Node::Map(entries, false) if !entries.is_empty() => emit_block_map(&mut out, entries, 0),
        Node::Seq(items, false) if !items.is_empty() => emit_block_seq(&mut out, items, 0),
        other => {
            out.push_str(&emit_inline(other));
            out.push('\n');
        }
    }
    Ok(out)
}

fn emit_block_map(out: &mut String, entries: &[(String, Node)], indent: usize) {
    let pad = " ".repeat(indent);
    for (key, value) in entries {
        if matches!(value, Node::Null) {
            continue;
        }
        out.push_str(&pad);
        out.push_str(&format_string(key));
        out.push(':');
        match value {
            Node::Map(children, false) if !children.is_empty() => {
                out.push('\n');
                emit_block_map(out, children, indent + 2);
            }
            Node::Seq(items, false) if !items.is_empty() => {
                out.push('\n');
                emit_block_seq(out, items, indent);
            }
            other => {
                out.push(' ');
                out.push_str(&emit_inline(other));
                out.push('\n');
            }
        }
    }
}

fn emit_block_seq(out: &mut String, items: &[Node], indent: usize) {
    let pad = " ".repeat(indent);
    for item in items {
        out.push_str(&pad);
        out.push('-');
        match item {
            Node::Map(children, false) if !children.is_empty() => {
                let mut nested = String::new();
                emit_block_map(&mut nested, children, indent + 2);
                // The first entry shares the dash's line.
                out.push(' ');
                out.push_str(&nested[indent + 2..]);
            }
            Node::Seq(children, false) if !children.is_empty() => {
                let mut nested = String::new();
                emit_block_seq(&mut nested, children, indent + 2);
                out.push(' ');
                out.push_str(&nested[indent + 2..]);
            }
            other => {
                out.push(' ');
                out.push_str(&emit_inline(other));
                out.push('\n');
            }
        }
    }
}

fn emit_inline(node: &Node) -> String {
    match node {
        Node::Null => String::new(),
        Node::Scalar(s) => s.clone(),
        Node::Seq(items, _) => {
            let parts: Vec<String> = items.iter().filter(|n| !matches!(n, Node::Null)).map(emit_inline).collect();
            format!("[{}]", parts.join(", "))
        }
        Node::Map(entries, _) => {
            let parts: Vec<String> = entries
                .iter()
                .filter(|(_, v)| !matches!(v, Node::Null))
                .map(|(k, v)| format!("{}: {}", format_string(k), emit_inline(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn looks_like_core_schema_value(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "null" | "~" | "true" | "false" | ".inf" | "-.inf" | "+.inf" | ".nan") {
        return true;
    }
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if let Some(hex) = s.strip_prefix("0x") {
        if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return true;
        }
    }
    if let Some(oct) = s.strip_prefix("0o") {
        if !oct.is_empty() && oct.chars().all(|c| ('0'..='7').contains(&c)) {
            return true;
        }
    }
    let is_float_like = digits.chars().any(|c| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '-' | '+'));
    is_float_like && s.parse::<f64>().is_ok()
}

fn can_be_plain(s: &str) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    if s.starts_with(' ') || s.ends_with(' ') || s.starts_with('\t') {
        return false;
    }
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        let next = s.chars().nth(1);
        let indicator_allowed = matches!(first, '-' | '?' | ':') && next.is_some_and(|c| !c.is_whitespace() && !",[]{}".contains(c));
        if !indicator_allowed {
            return false;
        }
    }
    if s.contains(": ") || s.contains(" #") || s.ends_with(':') {
        return false;
    }
    if s.chars().any(|c| matches!(c, ',' | '[' | ']' | '{' | '}')) {
        // Flow indicators would end a plain scalar inside flow collections.
        return false;
    }
    !s.chars().any(|c| c.is_control() || c == '\u{feff}')
}

fn format_string(s: &str) -> String {
    if s.is_empty() || looks_like_core_schema_value(s) {
        return format!("\"{}\"", escape_double(s));
    }
    if can_be_plain(s) {
        return s.to_string();
    }
    if s.chars().any(|c| c.is_control()) {
        return format!("\"{}\"", escape_double(s));
    }
    format!("'{}'", s.replace('\'', "''"))
}

pub(crate) fn escape_double(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// .NET's shortest round-trip formatting: plain decimals, switching to `E`
/// notation (two-digit signed exponent) below 1e-5 or from 1e15 up.
pub fn format_float(value: f64, shortest: String) -> String {
    if value.is_nan() {
        return ".NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { ".Inf".into() } else { "-.Inf".into() };
    }
    let magnitude = value.abs();
    if magnitude != 0.0 && (magnitude < 1e-5 || magnitude >= 1e15) {
        let sci = format!("{value:E}");
        if let Some((mantissa, exponent)) = sci.split_once('E') {
            let exp: i32 = exponent.parse().unwrap_or(0);
            let sign = if exp < 0 { '-' } else { '+' };
            return format!("{mantissa}E{sign}{:02}", exp.abs());
        }
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    shortest
}

struct NodeSerializer;

struct SeqBuilder {
    items: Vec<Node>,
}

struct MapBuilder {
    entries: Vec<(String, Node)>,
    pending_key: Option<String>,
    flow: bool,
}

struct VariantBuilder<B> {
    variant: &'static str,
    inner: B,
}

fn key_to_string(node: Node) -> Result<String, Error> {
    match node {
        Node::Scalar(s) => Ok(s.trim_matches('"').to_string()),
        _ => Err(Error("map keys must be scalars".into())),
    }
}

impl ser::Serializer for NodeSerializer {
    type Ok = Node;
    type Error = Error;
    type SerializeSeq = SeqBuilder;
    type SerializeTuple = SeqBuilder;
    type SerializeTupleStruct = SeqBuilder;
    type SerializeTupleVariant = VariantBuilder<SeqBuilder>;
    type SerializeMap = MapBuilder;
    type SerializeStruct = MapBuilder;
    type SerializeStructVariant = VariantBuilder<MapBuilder>;

    fn serialize_bool(self, v: bool) -> Result<Node, Error> {
        Ok(Node::Scalar(if v { "true" } else { "false" }.into()))
    }
    fn serialize_i8(self, v: i8) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_i16(self, v: i16) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_i32(self, v: i32) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_i64(self, v: i64) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_u8(self, v: u8) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_u16(self, v: u16) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_u32(self, v: u32) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_u64(self, v: u64) -> Result<Node, Error> {
        Ok(Node::Scalar(v.to_string()))
    }
    fn serialize_f32(self, v: f32) -> Result<Node, Error> {
        Ok(Node::Scalar(format_float(v as f64, v.to_string())))
    }
    fn serialize_f64(self, v: f64) -> Result<Node, Error> {
        Ok(Node::Scalar(format_float(v, v.to_string())))
    }
    fn serialize_char(self, v: char) -> Result<Node, Error> {
        Ok(Node::Scalar(format_string(&v.to_string())))
    }
    fn serialize_str(self, v: &str) -> Result<Node, Error> {
        Ok(Node::Scalar(format_string(v)))
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<Node, Error> {
        Ok(Node::Seq(v.iter().map(|b| Node::Scalar(b.to_string())).collect(), true))
    }
    fn serialize_none(self) -> Result<Node, Error> {
        Ok(Node::Null)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Node, Error> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<Node, Error> {
        Ok(Node::Null)
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<Node, Error> {
        Ok(Node::Null)
    }
    fn serialize_unit_variant(self, _name: &'static str, _index: u32, variant: &'static str) -> Result<Node, Error> {
        Ok(Node::Scalar(format_string(variant)))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, name: &'static str, value: &T) -> Result<Node, Error> {
        match name {
            VERBATIM => match serde_yaml::to_value(value) {
                Ok(serde_yaml::Value::String(text)) => Ok(Node::Scalar(text)),
                _ => Err(Error("verbatim scalars must be strings".into())),
            },
            FLOW => Ok(match value.serialize(self)? {
                Node::Map(entries, _) => Node::Map(entries, true),
                Node::Seq(items, _) => Node::Seq(items, true),
                other => other,
            }),
            _ => value.serialize(self),
        }
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Node, Error> {
        Ok(Node::Map(vec![(variant.to_string(), value.serialize(NodeSerializer)?)], false))
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<SeqBuilder, Error> {
        Ok(SeqBuilder { items: Vec::with_capacity(len.unwrap_or(0)) })
    }
    fn serialize_tuple(self, len: usize) -> Result<SeqBuilder, Error> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<SeqBuilder, Error> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<VariantBuilder<SeqBuilder>, Error> {
        Ok(VariantBuilder { variant, inner: SeqBuilder { items: Vec::with_capacity(len) } })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<MapBuilder, Error> {
        Ok(MapBuilder { entries: Vec::new(), pending_key: None, flow: false })
    }
    fn serialize_struct(self, name: &'static str, _len: usize) -> Result<MapBuilder, Error> {
        Ok(MapBuilder { entries: Vec::new(), pending_key: None, flow: FLOW_STRUCTS.contains(&name) })
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<VariantBuilder<MapBuilder>, Error> {
        Ok(VariantBuilder { variant, inner: MapBuilder { entries: Vec::new(), pending_key: None, flow: false } })
    }
}

impl SeqBuilder {
    fn finish(self) -> Node {
        let all_floats = !self.items.is_empty()
            && self.items.iter().all(|n| matches!(n, Node::Scalar(s) if s.parse::<f64>().is_ok() && s.contains(['.', 'E'])));
        Node::Seq(self.items, all_floats)
    }
}

impl ser::SerializeSeq for SeqBuilder {
    type Ok = Node;
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.items.push(value.serialize(NodeSerializer)?);
        Ok(())
    }
    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeTuple for SeqBuilder {
    type Ok = Node;
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeTupleStruct for SeqBuilder {
    type Ok = Node;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        ser::SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeTupleVariant for VariantBuilder<SeqBuilder> {
    type Ok = Node;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        ser::SerializeSeq::serialize_element(&mut self.inner, value)
    }
    fn end(self) -> Result<Node, Error> {
        Ok(Node::Map(vec![(self.variant.to_string(), self.inner.finish())], false))
    }
}

impl MapBuilder {
    fn finish(self) -> Node {
        Node::Map(self.entries, self.flow)
    }
}

impl ser::SerializeMap for MapBuilder {
    type Ok = Node;
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.pending_key = Some(key_to_string(key.serialize(NodeSerializer)?)?);
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let key = self.pending_key.take().ok_or_else(|| Error("value without key".into()))?;
        self.entries.push((key, value.serialize(NodeSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeStruct for MapBuilder {
    type Ok = Node;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), Error> {
        self.entries.push((key.to_string(), value.serialize(NodeSerializer)?));
        Ok(())
    }
    fn end(self) -> Result<Node, Error> {
        Ok(self.finish())
    }
}

impl ser::SerializeStructVariant for VariantBuilder<MapBuilder> {
    type Ok = Node;
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), Error> {
        ser::SerializeStruct::serialize_field(&mut self.inner, key, value)
    }
    fn end(self) -> Result<Node, Error> {
        Ok(Node::Map(vec![(self.variant.to_string(), self.inner.finish())], false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ustx::{PitchPoint, UExpression, UNote};

    #[test]
    fn note_matches_yamldotnet_output() {
        let mut note = UNote { position: 120, duration: 60, tone: 42, lyric: "あ".into(), ..Default::default() };
        note.pitch.add_point(PitchPoint::new(-5.0, 0.0, Default::default()));
        note.pitch.add_point(PitchPoint::new(5.0, 0.0, Default::default()));
        note.phoneme_expressions.push(UExpression { index: Some(0), abbr: "vel".into(), value: 123.0 });

        let actual = to_string(&note).unwrap();

        let expected = "position: 120
duration: 60
tone: 42
lyric: あ
pitch:
  data:
  - {x: -5, y: 0, shape: io}
  - {x: 5, y: 0, shape: io}
  snap_first: true
vibrato: {length: 0, period: 175, depth: 25, in: 10, out: 10, shift: 0, drift: 0, vol_link: 0}
tuning: 0
phoneme_expressions:
- {index: 0, abbr: vel, value: 123}
phoneme_overrides: []
";
        assert_eq!(actual, expected);
    }

    #[test]
    fn special_lyrics_are_quoted() {
        assert_eq!(format_string("null"), "\"null\"");
        assert_eq!(format_string("true"), "\"true\"");
        assert_eq!(format_string("-@"), "-@");
        assert_eq!(format_string("-,"), "'-,'");
        assert_eq!(format_string("\t- asdf"), "\"\\t- asdf\"");
        assert_eq!(format_string(""), "\"\"");
        assert_eq!(format_string("123"), "\"123\"");
    }

    #[test]
    fn floats_use_dotnet_exponent_style() {
        assert_eq!(format_float(0.000001, "0.000001".into()), "1E-06");
        assert_eq!(format_float(0.5, "0.5".into()), "0.5");
    }

    #[test]
    fn special_lyrics_round_trip() {
        for lyric in ["-@", "-&", "null", "true", "-,", "\t- asdf"] {
            let note = UNote { lyric: lyric.into(), ..Default::default() };
            let yaml = to_string(&note).unwrap();
            let parsed: UNote = serde_yaml::from_str(&yaml).unwrap();
            assert_eq!(parsed.lyric, lyric);
        }
    }
}
