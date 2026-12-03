//! `YamlValidator`: checks a YAML file against the type the app reads it into. The original
//! builds a JSON schema from the C# type by reflection; here each type's keys are written out as
//! a `Shape`, and the same checks run: unknown keys, values of the wrong kind, and enum values.

use std::mem::MaybeUninit;
use std::sync::LazyLock;

use unsafe_libyaml as sys;

/// A 1-based line and column, as YamlDotNet's marks count them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mark {
    pub line: usize,
    pub column: usize,
}

impl Mark {
    fn from_sys(mark: sys::yaml_mark_t) -> Mark {
        Mark { line: mark.line as usize + 1, column: mark.column as usize + 1 }
    }
}

pub enum Shape {
    /// A `string`: any scalar reads as one.
    Text,
    Bool,
    Number,
    Integer,
    /// An enum, by its member names.
    Choice(&'static [&'static str]),
    /// A dictionary keyed by text.
    Map(Box<Shape>),
    List(Box<Shape>),
    Section(Vec<Field>),
}

/// A key of a section: its `[Description]` and its value in a new instance, written as
/// `FormatDefault` shows it.
pub struct Field {
    pub name: &'static str,
    pub shape: Shape,
    pub description: &'static str,
    pub default: Option<&'static str>,
    /// `[YamlValues]`: where the values suggested for the key come from.
    pub values: Option<ValueSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueSource {
    SingerTypes,
    Phonemizers,
    DurTypes,
}

fn field(name: &'static str, shape: Shape, description: &'static str, default: Option<&'static str>) -> Field {
    Field { name, shape, description, default, values: None }
}

impl Field {
    fn values_from(self, source: ValueSource) -> Field {
        Field { values: Some(source), ..self }
    }
}

impl Shape {
    /// The JSON types the schema allows, but null, which every field allows.
    fn expected(&self) -> &'static str {
        match self {
            Shape::Text => "string, number, boolean",
            Shape::Bool => "boolean",
            Shape::Number => "number",
            Shape::Integer => "integer",
            Shape::Map(_) | Shape::Section(_) => "object",
            Shape::List(_) => "array",
            Shape::Choice(_) => "",
        }
    }
}

fn list(item: Shape) -> Shape {
    Shape::List(Box::new(item))
}

/// `Classic.VoicebankConfig`, with the C# descriptions, in declaration order as `KeysOf` lists them.
pub static VOICEBANK_CONFIG: LazyLock<Shape> = LazyLock::new(|| {
    use Shape::*;
    let symbol_set = Section(vec![
        field("preset", Choice(&["unknown", "hiragana", "arpabet"]), "The symbol set: unknown, hiragana or arpabet.", Some("unknown")),
        field("head", Text, "Symbol marking the start of a phrase.", Some("-")),
        field("tail", Text, "Symbol marking the end of a phrase.", Some("R")),
    ]);
    let subbank = Section(vec![
        field("color", Text, "Voice color, e.g. \"power\" or \"whisper\". Leave unspecified for the main bank.", None),
        field("prefix", Text, "Prefix of this subbank's aliases. Leave unspecified if none.", None),
        field("suffix", Text, "Suffix of this subbank's aliases, e.g. a pitch like \"C4\". Leave unspecified if none.", None),
        field("tone_ranges", list(Text), "Pitches this subbank is used for. Each range is written as \"C1-C4\" or \"C4\".", None),
    ]);
    Section(vec![
        field("name", Text, "Name shown for this singer. Overrides the name in character.txt.", None),
        field(
            "localized_names",
            Map(Box::new(Text)),
            "The singer's name in other languages, by language code, e.g. \"ja-JP: 名前\". Shown when OpenUtau uses that language.",
            None,
        ),
        field("search_terms", list(Text), "Extra words that find this singer in singer search, such as nicknames or romanized names.", None),
        field(
            "singer_type",
            Text,
            "Kind of voicebank: utau, enunu, diffsinger or voicevox. If unspecified, OpenUtau guesses from the files in the folder.",
            None,
        )
        .values_from(ValueSource::SingerTypes),
        field(
            "text_file_encoding",
            Text,
            "Encoding of the voicebank's text files, such as character.txt and oto.ini, e.g. shift_jis or utf-8. If unspecified, shift_jis. An oto.ini can declare its own with a #Charset: line.",
            None,
        ),
        field("image", Text, "Icon image, relative to the voicebank folder.", None),
        field("portrait", Text, "Portrait image shown in the piano roll, relative to the voicebank folder.", None),
        field("portrait_opacity", Number, "Opacity of the portrait, from 0 (transparent) to 1 (opaque).", Some("0.67")),
        field("portrait_height", Integer, "Height in pixels the portrait is scaled to. 0 scales portraits taller than 800 pixels down to 800.", Some("0")),
        field("author", Text, "Author of the voicebank.", None),
        field("voice", Text, "Voice provider.", None),
        field("web", Text, "Website of the voicebank.", None),
        field("version", Text, "Version of the voicebank.", None),
        field("sample", Text, "Audio file played by Play Sample, relative to the voicebank folder.", None),
        field(
            "default_phonemizer",
            Text,
            "Phonemizer selected when this singer is picked for a track, by its full type name, e.g. OpenUtau.Plugin.Builtin.JapanesePresampPhonemizer.",
            None,
        )
        .values_from(ValueSource::Phonemizers),
        field("symbol_set", symbol_set, "Describes the symbols used in aliases. Not used by OpenUtau at the moment.", None),
        field("subbanks", list(subbank), "Voice colors and pitch ranges, each picked by the prefix and suffix of its aliases.", None),
        field("use_filename_as_alias", Bool, "UTAU voicebanks only: also use each sample's file name, without extension, as an alias.", None),
    ])
});

/// `DiffSinger.DsConfig`, with the C# descriptions.
pub static DS_CONFIG: LazyLock<Shape> = LazyLock::new(|| {
    use Shape::*;
    let random_pitch_shifting = Section(vec![field(
        "range",
        list(Number),
        "Key shift range in semitones the acoustic model was trained with, as [lowest, highest]. Limits the key shift OpenUtau sends to the model.",
        None,
    )]);
    let augmentation_args = Section(vec![field("random_pitch_shifting", random_pitch_shifting, "Random pitch shifting used in training.", None)]);
    Section(vec![
        field("phonemes", Text, "Phoneme list of the models, relative to this folder.", Some("phonemes.txt")),
        field("languages", Text, "Language list of multi-language models, relative to this folder.", None),
        field("acoustic", Text, "Acoustic model (ONNX), relative to this folder.", None),
        field("vocoder", Text, "Vocoder, by the name of an installed dependency, e.g. nsf_hifigan.", None),
        field(
            "speakers",
            list(Text),
            "Speakers of a multi-speaker model: embedding files without the .emb extension, relative to this folder. A subbank suffix picks the speaker.",
            None,
        ),
        field("hidden_size", Integer, "Size of the speaker embeddings. Must match the model.", Some("256")),
        field("use_key_shift_embed", Bool, "The acoustic model takes a key shift input, which OpenUtau drives with the gender curve.", Some("false")),
        field("use_speed_embed", Bool, "The acoustic model takes a speed input, which OpenUtau drives with the velocity curve.", Some("false")),
        field("use_energy_embed", Bool, "The acoustic model takes an energy curve.", Some("false")),
        field("use_breathiness_embed", Bool, "The acoustic model takes a breathiness curve.", Some("false")),
        field("use_voicing_embed", Bool, "The acoustic model takes a voicing curve.", Some("false")),
        field("use_tension_embed", Bool, "The acoustic model takes a tension curve.", Some("false")),
        field("augmentation_args", augmentation_args, "Data augmentation the acoustic model was trained with.", None),
        field(
            "use_continuous_acceleration",
            Bool,
            "The models use continuous acceleration: max_depth is from 0 to 1 instead of steps out of 1000.",
            Some("false"),
        ),
        field("use_lang_id", Bool, "The models take a language for each phoneme (multi-language models).", Some("false")),
        field("use_shallow_diffusion", Bool, "Older name of use_variable_depth.", None),
        field(
            "use_variable_depth",
            Bool,
            "The acoustic model supports shallow diffusion, so the render depth can be lowered, down to max_depth.",
            None,
        ),
        field(
            "max_depth",
            Number,
            "Largest diffusion depth for shallow diffusion: steps out of 1000, or from 0 to 1 with use_continuous_acceleration.",
            Some("0"),
        ),
        field("dur", Text, "Duration model (ONNX), relative to this folder.", None),
        field(
            "dur_type",
            Text,
            "How the duration model predicts durations: \"abs\" for absolute durations, or \"rel\" for group-aware models, which take the word divisions and word durations. If unspecified, OpenUtau probes the duration model for the word inputs.",
            None,
        )
        .values_from(ValueSource::DurTypes),
        field("linguistic", Text, "Linguistic encoder (ONNX) of the duration, pitch or variance model, relative to this folder.", None),
        field("pitch", Text, "Pitch model (ONNX), relative to this folder.", None),
        field("variance", Text, "Variance model (ONNX), relative to this folder.", None),
        field("predict_dur", Bool, "The linguistic encoder takes words (word divisions and durations) instead of phoneme durations.", Some("true")),
        field("predict_energy", Bool, "The variance model predicts energy.", Some("true")),
        field("predict_breathiness", Bool, "The variance model predicts breathiness.", Some("true")),
        field("predict_voicing", Bool, "The variance model predicts voicing.", Some("false")),
        field("predict_tension", Bool, "The variance model predicts tension.", Some("false")),
        field("use_expr", Bool, "The pitch model takes an expressiveness input.", Some("false")),
        field("use_note_rest", Bool, "The pitch model takes which notes are rests.", Some("false")),
        field("sample_rate", Integer, "Sample rate in Hz. Must match the vocoder.",Some("44100")),
        field("hop_size", Integer, "Hop size in samples, the length of one frame. Must match the vocoder.", Some("512")),
        field("win_size", Integer, "Window size in samples. Must match the vocoder.", Some("2048")),
        field("fft_size", Integer, "FFT size. Must match the vocoder.", Some("2048")),
        field("num_mel_bins", Integer, "Number of mel bins. Must match the vocoder.", Some("128")),
        field("mel_fmin", Number, "Lowest mel frequency in Hz. Must match the vocoder.", Some("40")),
        field("mel_fmax", Number, "Highest mel frequency in Hz. Must match the vocoder.", Some("16000")),
        field("mel_base", Text, "Logarithm base of the mel spectrogram: 10 or e. Must match the vocoder.", Some("10")),
        field("mel_scale", Text, "Mel scale: slaney or htk. Must match the vocoder.", Some("slaney")),
    ])
});

#[derive(Debug)]
pub enum NodeKind {
    Scalar { value: String, plain: bool },
    Mapping(Vec<(Node, Node)>),
    Sequence(Vec<Node>),
    Alias,
}

/// A node and where it is. A mapping or sequence ends at its first token, as in YamlDotNet.
#[derive(Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub start: Mark,
    pub end: Mark,
}

impl Node {
    pub fn key_name(&self) -> String {
        match &self.kind {
            NodeKind::Scalar { value, .. } => value.clone(),
            _ => String::new(),
        }
    }
}

struct Event {
    kind: sys::yaml_event_type_t,
    start: Mark,
    end: Mark,
    scalar: Option<(String, bool)>,
}

/// libyaml's event parser over a copy of the text, which it reads in place.
struct Events {
    parser: Box<MaybeUninit<sys::yaml_parser_t>>,
    _input: Vec<u8>,
}

impl Events {
    fn new(text: &str) -> Option<Events> {
        let input = text.as_bytes().to_vec();
        let mut parser = Box::new(MaybeUninit::<sys::yaml_parser_t>::uninit());
        // SAFETY: the parser is boxed, so it does not move; `input` is heap memory owned next to it
        // and outlives it, as `Drop` deletes the parser first.
        unsafe {
            if sys::yaml_parser_initialize(parser.as_mut_ptr()).fail {
                return None;
            }
            sys::yaml_parser_set_encoding(parser.as_mut_ptr(), sys::YAML_UTF8_ENCODING);
            sys::yaml_parser_set_input_string(parser.as_mut_ptr(), input.as_ptr(), input.len() as u64);
        }
        Some(Events { parser, _input: input })
    }

    fn next(&mut self) -> Option<Event> {
        let mut event = MaybeUninit::<sys::yaml_event_t>::uninit();
        // SAFETY: a parsed event is read, copied out and deleted before the next one.
        unsafe {
            if sys::yaml_parser_parse(self.parser.as_mut_ptr(), event.as_mut_ptr()).fail {
                return None;
            }
            let event = event.assume_init_mut();
            let scalar = (event.type_ == sys::YAML_SCALAR_EVENT).then(|| {
                let data = event.data.scalar;
                let bytes = std::slice::from_raw_parts(data.value, data.length as usize);
                (String::from_utf8_lossy(bytes).into_owned(), data.style == sys::YAML_PLAIN_SCALAR_STYLE)
            });
            let copied = Event { kind: event.type_, start: Mark::from_sys(event.start_mark), end: Mark::from_sys(event.end_mark), scalar };
            sys::yaml_event_delete(event);
            Some(copied)
        }
    }

    fn node(&mut self, first: Event) -> Option<Node> {
        let kind = match first.kind {
            sys::YAML_SCALAR_EVENT => {
                let (value, plain) = first.scalar?;
                NodeKind::Scalar { value, plain }
            }
            sys::YAML_ALIAS_EVENT => NodeKind::Alias,
            sys::YAML_MAPPING_START_EVENT => {
                let mut pairs = Vec::new();
                loop {
                    let event = self.next()?;
                    if event.kind == sys::YAML_MAPPING_END_EVENT {
                        break;
                    }
                    let key = self.node(event)?;
                    let value_event = self.next()?;
                    pairs.push((key, self.node(value_event)?));
                }
                NodeKind::Mapping(pairs)
            }
            sys::YAML_SEQUENCE_START_EVENT => {
                let mut items = Vec::new();
                loop {
                    let event = self.next()?;
                    if event.kind == sys::YAML_SEQUENCE_END_EVENT {
                        break;
                    }
                    items.push(self.node(event)?);
                }
                NodeKind::Sequence(items)
            }
            _ => return None,
        };
        // YamlDotNet, which the original validates with, ends a mapping or sequence where it
        // starts; libyaml ends a flow one after its `{` or `[`.
        let end = if matches!(kind, NodeKind::Scalar { .. } | NodeKind::Alias) { first.end } else { first.start };
        Some(Node { kind, start: first.start, end })
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: the parser was initialized in `new`.
        unsafe { sys::yaml_parser_delete(self.parser.as_mut_ptr()) }
    }
}

/// The first document's root node; `None` for broken YAML or an empty stream.
pub fn parse(text: &str) -> Option<Node> {
    let mut events = Events::new(text)?;
    loop {
        let event = events.next()?;
        match event.kind {
            sys::YAML_DOCUMENT_START_EVENT => break,
            sys::YAML_STREAM_END_EVENT => return None,
            _ => {}
        }
    }
    let first = events.next()?;
    if first.kind == sys::YAML_DOCUMENT_END_EVENT {
        return None;
    }
    events.node(first)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JsonType {
    Null,
    Boolean,
    Integer,
    Number,
    String,
    Object,
    Array,
}

/// `ScalarToJson`: plain scalars resolve by the YAML 1.2 core schema; quoted ones are strings.
fn json_type(node: &Node) -> JsonType {
    static INTEGER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"^[-+]?[0-9]+$").unwrap());
    static FLOAT: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$").unwrap());
    match &node.kind {
        NodeKind::Mapping(_) => JsonType::Object,
        NodeKind::Sequence(_) => JsonType::Array,
        NodeKind::Alias => JsonType::Null,
        NodeKind::Scalar { plain: false, .. } => JsonType::String,
        NodeKind::Scalar { value, plain: true } => match value.as_str() {
            "" | "~" | "null" | "Null" | "NULL" => JsonType::Null,
            "true" | "True" | "TRUE" | "false" | "False" | "FALSE" => JsonType::Boolean,
            text if INTEGER.is_match(text) && text.parse::<i64>().is_ok() => JsonType::Integer,
            text if FLOAT.is_match(text) => match text.parse::<f64>() {
                Ok(number) if number.fract() == 0.0 => JsonType::Integer,
                _ => JsonType::Number,
            },
            _ => JsonType::String,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// The text is not valid YAML. Detail: the parser's message.
    Syntax,
    /// A key the app does not read, usually a typo. Detail: the key.
    UnknownKey,
    /// A value of the wrong kind. Detail: the expected kinds, e.g. "number".
    WrongType,
    /// Anything else the schema or the app's reader rejects. Detail: their message.
    Invalid,
}

/// A problem in the file; the end is exclusive. Errors keep the app from loading the file,
/// warnings are parts it ignores.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    pub path: String,
    pub detail: String,
    pub start: Mark,
    pub end: Mark,
    pub is_error: bool,
}

struct Place<'a> {
    path: String,
    key: Option<&'a Node>,
}

/// `FromSchemaError`: unknown keys and values spanning lines point at their key.
fn diagnostic(kind: DiagnosticKind, detail: String, node: &Node, place: &Place) -> Diagnostic {
    let (mut start, mut end) = (node.start, node.end);
    if let Some(key) = place.key {
        if kind == DiagnosticKind::UnknownKey || start.line != end.line {
            (start, end) = (key.start, key.end);
        }
    }
    Diagnostic { kind, path: place.path.clone(), detail, start, end, is_error: false }
}

fn check(node: &Node, shape: &Shape, place: &Place, diagnostics: &mut Vec<Diagnostic>) {
    let json = json_type(node);
    let type_fits = match shape {
        Shape::Text => !matches!(json, JsonType::Object | JsonType::Array),
        Shape::Bool => matches!(json, JsonType::Boolean | JsonType::Null),
        Shape::Number => matches!(json, JsonType::Integer | JsonType::Number | JsonType::Null),
        Shape::Integer => matches!(json, JsonType::Integer | JsonType::Null),
        Shape::Map(_) | Shape::Section(_) => matches!(json, JsonType::Object | JsonType::Null),
        Shape::List(_) => matches!(json, JsonType::Array | JsonType::Null),
        Shape::Choice(names) => {
            let fits = json == JsonType::String && matches!(&node.kind, NodeKind::Scalar { value, .. } if names.contains(&value.as_str()));
            if !fits {
                diagnostics.push(diagnostic(DiagnosticKind::Invalid, "Value should match one of the values specified by the enum".into(), node, place));
            }
            return;
        }
    };
    if !type_fits {
        diagnostics.push(diagnostic(DiagnosticKind::WrongType, shape.expected().into(), node, place));
        return;
    }
    match (&node.kind, shape) {
        (NodeKind::Mapping(pairs), Shape::Map(value_shape)) => {
            for (key, value) in pairs {
                let child = Place { path: format!("{}/{}", place.path, escape_pointer(&key.key_name())), key: Some(key) };
                check(value, value_shape, &child, diagnostics);
            }
        }
        (NodeKind::Mapping(pairs), Shape::Section(keys)) => {
            for (key, value) in pairs {
                let name = key.key_name();
                let child = Place { path: format!("{}/{}", place.path, escape_pointer(&name)), key: Some(key) };
                match keys.iter().find(|field| field.name == name) {
                    Some(field) => check(value, &field.shape, &child, diagnostics),
                    None => diagnostics.push(diagnostic(DiagnosticKind::UnknownKey, name, value, &child)),
                }
            }
        }
        (NodeKind::Sequence(items), Shape::List(item_shape)) => {
            for (index, item) in items.iter().enumerate() {
                check(item, item_shape, &Place { path: format!("{}/{index}", place.path), key: None }, diagnostics);
            }
        }
        _ => {}
    }
}

/// A known key and where it is, for its tip on hover: a section's field, or an entry of a map,
/// which has only its value's shape.
pub struct KeyTip {
    pub start: Mark,
    pub end: Mark,
    pub name: String,
    pub field: Option<&'static Field>,
    pub shape: &'static Shape,
}

/// `DescribeKeyAt` for every key at once: the keys the type knows, in the sections it knows.
pub fn key_tips(root: &Node, shape: &'static Shape) -> Vec<KeyTip> {
    let mut tips = Vec::new();
    collect_key_tips(root, shape, &mut tips);
    tips
}

fn collect_key_tips(node: &Node, shape: &'static Shape, tips: &mut Vec<KeyTip>) {
    match (&node.kind, shape) {
        (NodeKind::Mapping(pairs), Shape::Section(fields)) => {
            for (key, value) in pairs {
                let name = key.key_name();
                if let Some(field) = fields.iter().find(|field| field.name == name) {
                    tips.push(KeyTip { start: key.start, end: key.end, name, field: Some(field), shape: &field.shape });
                    collect_key_tips(value, &field.shape, tips);
                }
            }
        }
        (NodeKind::Mapping(pairs), Shape::Map(value_shape)) => {
            for (key, value) in pairs {
                tips.push(KeyTip { start: key.start, end: key.end, name: key.key_name(), field: None, shape: value_shape });
                collect_key_tips(value, value_shape, tips);
            }
        }
        (NodeKind::Sequence(items), Shape::List(item_shape)) => {
            for item in items {
                collect_key_tips(item, item_shape, tips);
            }
        }
        _ => {}
    }
}

pub enum Suggestion {
    Key(&'static Field),
    Value { text: String, description: Option<String> },
}

impl Suggestion {
    pub fn text(&self) -> &str {
        match self {
            Suggestion::Key(field) => field.name,
            Suggestion::Value { text, .. } => text,
        }
    }
}

/// `YamlSuggestions`: what can be typed at the caret, replacing the text from `start_column`.
pub struct Suggestions {
    pub start_column: usize,
    pub items: Vec<Suggestion>,
}

const PLACEHOLDER: &str = "__openutau_suggestion__";
static KEY_LINE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^(?<indent>\s*(?:-\s+)*)(?<partial>[A-Za-z0-9_]*)$").unwrap());
static VALUE_LINE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^(?<key>\s*(?:-\s+)*[A-Za-z0-9_]+):\s+(?<partial>[A-Za-z0-9_.\-]*)$").unwrap());

/// `SuggestAt`: for the caret (1-based line and column, in characters) at the end of a line,
/// the keys the section there takes and doesn't have yet, or the known values of the key.
/// `None` if there are none, or if the rest of the file isn't valid YAML.
pub fn suggest_at(text: &str, shape: &'static Shape, line: usize, column: usize) -> Option<Suggestions> {
    let lines: Vec<&str> = text.split('\n').collect();
    let line_text = lines.get(line.checked_sub(1)?)?.trim_end_matches('\r');
    let before: String = line_text.chars().take(column.checked_sub(1)?).collect();
    if before.chars().count() != column - 1 || !line_text[before.len()..].trim().is_empty() {
        return None;
    }
    // The line being typed is replaced by a placeholder, so the file is valid YAML.
    let parse_with = |replacement: &str| {
        let mut replaced: Vec<&str> = lines.clone();
        replaced[line - 1] = replacement;
        parse(&replaced.join("\n"))
    };
    if let Some(captures) = KEY_LINE.captures(&before) {
        let indent = &captures["indent"];
        let root = parse_with(&format!("{indent}{PLACEHOLDER}: ~"))?;
        let (fields, present) = find_section(&root, shape)?;
        let items: Vec<Suggestion> = fields.iter().filter(|field| !present.contains(&field.name.to_string())).map(Suggestion::Key).collect();
        return (!items.is_empty()).then(|| Suggestions { start_column: indent.chars().count() + 1, items });
    }
    let captures = VALUE_LINE.captures(&before)?;
    let key = &captures["key"];
    let root = parse_with(&format!("{key}: {PLACEHOLDER}"))?;
    let at = Mark { line, column: key.len() - key.trim_start_matches([' ', '-']).len() + 1 };
    let tips = key_tips(&root, shape);
    let tip = tips.iter().find(|tip| tip.start <= at && at < tip.end)?;
    let items = values_of(tip.field.and_then(|field| field.values), tip.shape);
    (!items.is_empty()).then(|| Suggestions { start_column: column - captures["partial"].chars().count(), items })
}

/// `ValuesOf`: a `[YamlValues]` source's values, else true/false or an enum's names.
fn values_of(source: Option<ValueSource>, shape: &Shape) -> Vec<Suggestion> {
    let plain = |text: &str| Suggestion::Value { text: text.to_string(), description: None };
    match (source, shape) {
        (Some(ValueSource::SingerTypes), _) => ["utau", "enunu", "diffsinger", "voicevox"].into_iter().map(plain).collect(),
        (Some(ValueSource::Phonemizers), _) => openutau_core::api::phonemizer::all_factories()
            .into_iter()
            .map(|factory| Suggestion::Value { description: Some(factory.to_string()), text: factory.id })
            .collect(),
        (Some(ValueSource::DurTypes), _) => [
            ("abs", "The duration model predicts absolute phoneme durations."),
            ("rel", "The duration model splits each word's frame budget, so it takes word_div and word_dur."),
        ]
        .into_iter()
        .map(|(text, description)| Suggestion::Value { text: text.to_string(), description: Some(description.to_string()) })
        .collect(),
        (None, Shape::Bool) => ["true", "false"].into_iter().map(plain).collect(),
        (None, Shape::Choice(names)) => names.iter().copied().map(plain).collect(),
        (None, _) => Vec::new(),
    }
}

/// `FindSection`: the fields of the section holding the placeholder key, and the keys it has.
fn find_section(node: &Node, shape: &'static Shape) -> Option<(&'static [Field], Vec<String>)> {
    match (&node.kind, shape) {
        (NodeKind::Mapping(pairs), _) if pairs.iter().any(|(key, _)| key.key_name() == PLACEHOLDER) => match shape {
            Shape::Section(fields) => Some((fields, pairs.iter().map(|(key, _)| key.key_name()).collect())),
            _ => None,
        },
        (NodeKind::Mapping(pairs), Shape::Section(fields)) => pairs.iter().find_map(|(key, value)| {
            let name = key.key_name();
            let field = fields.iter().find(|field| field.name == name)?;
            find_section(value, &field.shape)
        }),
        (NodeKind::Mapping(pairs), Shape::Map(value_shape)) => pairs.iter().find_map(|(_, value)| find_section(value, value_shape)),
        (NodeKind::Sequence(items), Shape::List(item_shape)) => items.iter().find_map(|item| find_section(item, item_shape)),
        _ => None,
    }
}

fn escape_pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// `Validate` after the text parsed: the schema's findings, then the app's reader, which is the
/// ground truth. If the reader fails, the file does not load, so every problem but unknown keys
/// is an error, and the reader's own error is added unless an error is on its line already.
pub fn validate(root: Option<&Node>, shape: &Shape, reader_error: Option<Diagnostic>) -> Vec<Diagnostic> {
    let Some(root) = root else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    check(root, shape, &Place { path: String::new(), key: None }, &mut diagnostics);
    if let Some(reader_error) = reader_error {
        for d in &mut diagnostics {
            d.is_error = d.kind != DiagnosticKind::UnknownKey;
        }
        if !diagnostics.iter().any(|d| d.is_error && d.start.line == reader_error.start.line) {
            diagnostics.push(Diagnostic { is_error: true, ..reader_error });
        }
    }
    for d in &mut diagnostics {
        if d.start.line == 0 {
            (d.start, d.end) = (Mark { line: 1, column: 1 }, Mark { line: 1, column: 2 });
        }
    }
    diagnostics.dedup_by(|a, b| a.kind == b.kind && a.path == b.path && a.start == b.start);
    diagnostics.sort_by_key(|d| d.start);
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate_text(text: &str, shape: &Shape, reader_error: Option<Diagnostic>) -> Vec<Diagnostic> {
        validate(parse(text).as_ref(), shape, reader_error)
    }

    fn suggested(suggestions: Option<Suggestions>) -> Option<(usize, Vec<String>)> {
        suggestions.map(|s| (s.start_column, s.items.iter().map(|item| item.text().to_string()).collect()))
    }

    #[test]
    fn a_new_line_in_a_subbank_suggests_the_keys_it_does_not_have_yet() {
        let text = "name: a\nsubbanks:\n- prefix: x\n  \n";

        let suggestions = suggested(suggest_at(text, &VOICEBANK_CONFIG, 4, 3));

        assert_eq!(suggestions, Some((3, vec!["color".to_string(), "suffix".to_string(), "tone_ranges".to_string()])));
    }

    #[test]
    fn top_level_keys_come_in_declaration_order_without_the_present_ones() {
        let suggestions = suggested(suggest_at("name: a\nsi", &VOICEBANK_CONFIG, 2, 3)).unwrap();

        assert_eq!(suggestions.0, 1);
        assert_eq!(suggestions.1[..3], ["localized_names", "search_terms", "singer_type"]);
        assert!(!suggestions.1.contains(&"name".to_string()));
    }

    #[test]
    fn a_boolean_value_suggests_true_and_false_from_the_typed_part() {
        let suggestions = suggested(suggest_at("use_filename_as_alias: tr", &VOICEBANK_CONFIG, 1, 26));

        assert_eq!(suggestions, Some((24, vec!["true".to_string(), "false".to_string()])));
    }

    #[test]
    fn a_value_source_gives_its_values_with_descriptions() {
        let suggestions = suggest_at("dur_type: ", &DS_CONFIG, 1, 11).unwrap();

        let Suggestion::Value { text, description } = &suggestions.items[1] else { panic!("a value") };
        assert_eq!((text.as_str(), description.is_some()), ("rel", true));
    }

    #[test]
    fn a_text_value_or_a_caret_before_text_has_no_suggestion() {
        assert!(suggest_at("name: ", &VOICEBANK_CONFIG, 1, 7).is_none());
        assert!(suggest_at("name: a", &VOICEBANK_CONFIG, 1, 1).is_none());
    }

    #[test]
    fn keys_of_known_sections_and_map_entries_get_tips_and_unknown_keys_do_not() {
        let root = parse("symbol_set:\n  preset: arpabet\nlocalized_names:\n  ja-JP: a\nnmae: b\n").unwrap();

        let tips = key_tips(&root, &VOICEBANK_CONFIG);

        let names: Vec<_> = tips.iter().map(|tip| (tip.name.as_str(), tip.start.line, tip.field.map(|f| f.default))).collect();
        assert_eq!(names, [("symbol_set", 1, Some(None)), ("preset", 2, Some(Some("unknown"))), ("localized_names", 3, Some(None)), ("ja-JP", 4, None)]);
        assert_eq!(tips[1].end, Mark { line: 2, column: 9 });
    }

    fn summary(diagnostics: &[Diagnostic]) -> Vec<(DiagnosticKind, &str, usize, usize, bool)> {
        diagnostics.iter().map(|d| (d.kind, d.detail.as_str(), d.start.line, d.start.column, d.is_error)).collect()
    }

    #[test]
    fn a_yes_where_a_boolean_goes_is_a_wrong_type_warning_at_the_value() {
        let diagnostics = validate_text("name: a\nuse_filename_as_alias: yes\n", &VOICEBANK_CONFIG, None);

        assert_eq!(summary(&diagnostics), [(DiagnosticKind::WrongType, "boolean", 2, 24, false)]);
        assert_eq!(diagnostics[0].end, Mark { line: 2, column: 27 });
    }

    #[test]
    fn an_unknown_key_in_a_subbank_is_a_warning_at_the_key() {
        let diagnostics = validate_text("subbanks:\n- colour: Soft\n  prefix: ''\n", &VOICEBANK_CONFIG, None);

        assert_eq!(summary(&diagnostics), [(DiagnosticKind::UnknownKey, "colour", 2, 3, false)]);
        assert_eq!(diagnostics[0].path, "/subbanks/0/colour");
    }

    #[test]
    fn text_fields_take_any_scalar_but_not_a_list() {
        let diagnostics = validate_text("version: 1.0\nauthor: true\nweb: [a, b]\n", &VOICEBANK_CONFIG, None);

        assert_eq!(summary(&diagnostics), [(DiagnosticKind::WrongType, "string, number, boolean", 3, 6, false)]);
    }

    #[test]
    fn a_whole_float_counts_as_an_integer_and_a_quoted_number_does_not() {
        let diagnostics = validate_text("portrait_height: 800.0\nportrait_opacity: '0.5'\n", &VOICEBANK_CONFIG, None);

        assert_eq!(summary(&diagnostics), [(DiagnosticKind::WrongType, "number", 2, 19, false)]);
    }

    #[test]
    fn a_symbol_set_preset_outside_the_enum_is_invalid() {
        let diagnostics = validate_text("symbol_set:\n  preset: kana\n", &VOICEBANK_CONFIG, None);

        assert_eq!(summary(&diagnostics), [(DiagnosticKind::Invalid, "Value should match one of the values specified by the enum", 2, 11, false)]);
    }

    #[test]
    fn when_the_reader_fails_type_problems_become_errors_and_unknown_keys_stay_warnings() {
        let reader_error = Diagnostic {
            kind: DiagnosticKind::Invalid,
            path: String::new(),
            detail: "invalid type".into(),
            start: Mark { line: 2, column: 19 },
            end: Mark { line: 2, column: 20 },
            is_error: false,
        };

        let diagnostics = validate_text("nmae: a\nportrait_height: tall\n", &VOICEBANK_CONFIG, Some(reader_error));

        assert_eq!(
            summary(&diagnostics),
            [(DiagnosticKind::UnknownKey, "nmae", 1, 1, false), (DiagnosticKind::WrongType, "integer", 2, 18, true)]
        );
    }

    #[test]
    fn the_nested_range_of_a_ds_config_takes_numbers() {
        let diagnostics = validate_text("augmentation_args:\n  random_pitch_shifting:\n    range: [-5, x]\n", &DS_CONFIG, None);

        assert_eq!(summary(&diagnostics), [(DiagnosticKind::WrongType, "number", 3, 17, false)]);
    }

    #[test]
    fn an_empty_document_has_no_problems() {
        assert!(validate_text("# only a comment\n", &VOICEBANK_CONFIG, None).is_empty());
    }
}
