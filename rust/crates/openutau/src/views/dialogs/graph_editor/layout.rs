//! The node views of `ExpressionGraphCanvas.BuildNode`, laid out as Avalonia lays out their grid
//! of input dot, label, field and output columns, in node layer coordinates relative to the node.
//! Sizes were measured on the original.

use openutau_core::format::expression_graph_yaml::format_single;
use openutau_core::ustx::UProject;
use openutau_expression_graph::{
    expression_choices, node_type, parameters_of, GraphNodeParameter, GraphParameterKind, RendererCapabilities,
    UExpressionGraph, UGraphNode,
};

use crate::views::paint::Rect;

pub const DOT_SIZE: f32 = 10.0;
pub const CONTROL_HEIGHT: f32 = 20.0;
pub const TEXT_HEIGHT: f32 = 16.0;
pub const HEADER_HEIGHT: f32 = 22.0;
pub const CORNER_RADIUS: f32 = 4.0;
/// The title's `Margin="6,3"`.
pub const TITLE_OFFSET: (f32, f32) = (7.0, 4.0);
/// The Fluent horizontal `Slider`, header and tick rows included.
pub const SLIDER_HEIGHT: f32 = 50.0;
pub const SLIDER_THUMB: f32 = 20.0;
const MIN_WIDTH: f32 = 80.0;
const NUMBER_WIDTH: f32 = 48.0;
const PICKER_WIDTH: f32 = 150.0;
const SLIDER_MIN_WIDTH: f32 = 140.0;
const BORDER: f32 = 1.0;
const BODY_SPACING: f32 = 2.0;
const BODY_BOTTOM: f32 = 4.0;
const INPUT_COLUMN: f32 = DOT_SIZE - 1.0;
const LABEL_MARGIN: f32 = 6.0;
const FIELD_MARGIN_RIGHT: f32 = 6.0;
const FIELD_MARGIN_Y: f32 = 1.0;
const OUTPUT_DOT_MARGIN: f32 = 4.0;
/// `ChoiceWidth`: room for the arrow and the padding beside the longest option.
const CHOICE_PADDING: f32 = 40.0;
/// A text box's border and padding on both sides.
const TEXT_BOX_PADDING: f32 = 10.0;
const UNKNOWN_MARGIN: (f32, f32) = (6.0, 2.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderKind {
    Neutral,
    Output,
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExpressionChoice {
    pub abbr: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub enum FieldKind {
    /// An empty number removes the parameter when `allow_empty`.
    Number { name: String, text: String, allow_empty: bool },
    Text { name: String, text: String },
    Choice { name: String, options: &'static [&'static str], selected: String },
    Expression { name: String, choices: Vec<ExpressionChoice>, selected: Option<usize> },
    Bool { name: String, checked: bool },
    Slider { parameter: &'static GraphNodeParameter, value: f64 },
}

#[derive(Clone, Debug)]
pub struct Field {
    pub kind: FieldKind,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub struct Label {
    pub text: String,
    pub x: f32,
    /// The top of the 16 px line.
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct InputDot {
    pub port: String,
    pub center: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct OutputDot {
    pub index: usize,
    pub center: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct NodeLayout {
    pub id: i32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub title: String,
    pub header: HeaderKind,
    /// Why the node won't do anything, shown as its tooltip.
    pub problem: Option<String>,
    pub labels: Vec<Label>,
    pub fields: Vec<Field>,
    pub inputs: Vec<InputDot>,
    pub outputs: Vec<OutputDot>,
}

impl NodeLayout {
    pub fn bounds(&self) -> Rect {
        Rect::new(self.x, self.y, self.width, self.height)
    }

    pub fn header_bounds(&self) -> Rect {
        Rect::new(self.x, self.y, self.width, HEADER_HEIGHT + BORDER)
    }
}

/// What laying out a node needs besides the node.
pub struct LayoutContext<'a> {
    pub project: &'a UProject,
    pub graph: &'a UExpressionGraph,
    pub renderer: Option<&'a dyn RendererCapabilities>,
    /// The width of 12 px text, and of the semibold titles.
    pub text_width: &'a dyn Fn(&str) -> f32,
    pub title_width: &'a dyn Fn(&str) -> f32,
    pub strings: &'a dyn Fn(&str) -> Option<&'static str>,
}

impl LayoutContext<'_> {
    fn text(&self, key: &str, fallback: String) -> String {
        (self.strings)(key).map_or(fallback, str::to_string)
    }

    fn width(&self, text: &str) -> f32 {
        (self.text_width)(text).ceil()
    }
}

pub fn humanize(name: &str) -> String {
    let text = name.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

pub fn node_title(strings: &dyn Fn(&str) -> Option<&'static str>, kind: Option<&str>) -> String {
    let fallback = humanize(kind.unwrap_or("?"));
    strings(&format!("expressiongraph.node.{}", kind.unwrap_or(""))).map_or(fallback, str::to_string)
}

/// The rows of `BuildNode`'s grid before they are measured.
struct Row {
    input: Option<String>,
    label: Option<String>,
    field: Option<FieldKind>,
    output: Option<(usize, String)>,
    /// The columns the field spans, of 1 (labels), 2 (fields) and 3 (outputs).
    span: (usize, usize),
}

pub fn layout_node(node: &UGraphNode, context: &LayoutContext) -> NodeLayout {
    let kind = node.kind.as_deref();
    let title = node_title(context.strings, kind);
    let Some(node_type) = node_type(kind) else {
        return unknown_node(node, title, context);
    };
    let linked = |port: &str| context.graph.links.iter().any(|l| l.to == node.id && l.to_port.as_deref() == Some(port));
    let outputs: Vec<String> = node_type
        .outputs
        .iter()
        .map(|name| if node_type.outputs.len() > 1 { humanize(name) } else { context.text("expressiongraph.output", "Out".into()) })
        .collect();
    let fields_beside_output = !outputs.is_empty() && !node_type.ports.is_empty();
    let span = |has_label: bool, has_output: bool| {
        let first = if has_label { 2 } else { 1 };
        let last = if has_output || fields_beside_output { 2 } else { 3 };
        (first, last)
    };

    let mut rows = Vec::new();
    for i in 0..node_type.ports.len().max(outputs.len()) {
        let output = outputs.get(i).map(|label| (i, label.clone()));
        let Some(&port) = node_type.ports.get(i) else {
            rows.push(Row { input: None, label: None, field: None, output, span: (1, 1) });
            continue;
        };
        let parameter = parameters_of(kind).iter().find(|p| p.name == port);
        let label = match parameter {
            Some(parameter) => parameter_label(parameter, context),
            None if node_type.is_output() => context.text("expressiongraph.input", "In".into()),
            None => humanize(port),
        };
        let field = (!linked(port)).then(|| match parameter {
            Some(parameter) => parameter_field(node, parameter, context),
            None => {
                let fallback = format_single(node_type.port_defaults[i]);
                let text = node.get_string(port).map_or(fallback, str::to_string);
                FieldKind::Number { name: port.to_string(), text, allow_empty: false }
            }
        });
        let span = span(true, output.is_some());
        rows.push(Row { input: Some(port.to_string()), label: Some(label), field, output, span });
    }
    for parameter in parameters_of(kind).iter().filter(|p| !node_type.ports.contains(&p.name)) {
        let label = parameter.labeled.then(|| parameter_label(parameter, context));
        let span = span(label.is_some(), false);
        rows.push(Row { input: None, label, field: Some(parameter_field(node, parameter, context)), output: None, span });
    }

    let mut layout = arrange(node, title, &rows, context);
    layout.problem = problem(node, node_type.needs_abbr(), context);
    layout.header = match (&layout.problem, node_type.is_output()) {
        (Some(_), _) => HeaderKind::Warning,
        (None, true) => HeaderKind::Output,
        (None, false) => HeaderKind::Neutral,
    };
    layout
}

fn unknown_node(node: &UGraphNode, title: String, context: &LayoutContext) -> NodeLayout {
    let text = context.text("expressiongraph.unknownnode", "Unknown node: this version can't run it.".into());
    let (margin_x, margin_y) = UNKNOWN_MARGIN;
    let content = context.width(&text) + 2.0 * margin_x;
    let width = (content.max(header_width(&title, context)) + 2.0 * BORDER).max(MIN_WIDTH);
    let top = body_top() + margin_y;
    NodeLayout {
        id: node.id,
        x: node.x,
        y: node.y,
        width,
        height: top + TEXT_HEIGHT + margin_y + BODY_BOTTOM + BORDER,
        title,
        header: HeaderKind::Neutral,
        problem: None,
        labels: vec![Label { text, x: BORDER + margin_x, y: top }],
        fields: Vec::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
    }
}

fn body_top() -> f32 {
    BORDER + HEADER_HEIGHT + BODY_SPACING
}

fn header_width(title: &str, context: &LayoutContext) -> f32 {
    (context.title_width)(title).ceil() + 2.0 * (TITLE_OFFSET.0 - BORDER)
}

fn parameter_label(parameter: &GraphNodeParameter, context: &LayoutContext) -> String {
    context.text(&format!("expressiongraph.param.{}", parameter.name), humanize(parameter.name))
}

fn parameter_field(node: &UGraphNode, parameter: &'static GraphNodeParameter, context: &LayoutContext) -> FieldKind {
    let value = node.get_string(parameter.name);
    let name = parameter.name.to_string();
    match parameter.kind {
        GraphParameterKind::Slider => {
            let initial = value.or(parameter.default).and_then(|text| text.trim().parse::<f64>().ok());
            let initial = initial.filter(|v| v.is_finite()).unwrap_or(parameter.minimum);
            FieldKind::Slider { parameter, value: initial.clamp(parameter.minimum, parameter.maximum) }
        }
        GraphParameterKind::Bool => FieldKind::Bool { name, checked: matches!(value, Some("true" | "True" | "1")) },
        GraphParameterKind::Choice => {
            let selected = value.or(parameter.default).unwrap_or("").to_string();
            FieldKind::Choice { name, options: parameter.options, selected }
        }
        GraphParameterKind::Expression => {
            let renderer = context.graph.renderer.as_deref().and(context.renderer);
            let mut choices: Vec<ExpressionChoice> = expression_choices(context.project, node.kind.as_deref(), renderer)
                .into_iter()
                .map(|d| ExpressionChoice { abbr: d.abbr.clone(), label: format!("{}  {}", d.abbr.to_uppercase(), d.name) })
                .collect();
            if let Some(value) = value.filter(|v| !v.is_empty() && !choices.iter().any(|c| c.abbr == *v)) {
                let missing = context.text("expressiongraph.missing", "unavailable".into());
                choices.insert(0, ExpressionChoice { abbr: value.to_string(), label: format!("{}  ({missing})", value.to_uppercase()) });
            }
            let selected = value.and_then(|v| choices.iter().position(|c| c.abbr == v));
            FieldKind::Expression { name, choices, selected }
        }
        GraphParameterKind::Number => {
            FieldKind::Number { name, text: value.unwrap_or("").to_string(), allow_empty: parameter.default.is_none() }
        }
        GraphParameterKind::Text => FieldKind::Text { name, text: value.unwrap_or("").to_string() },
    }
}

/// `Problem`: why a node that reads or drives an expression won't do anything.
fn problem(node: &UGraphNode, needs_abbr: bool, context: &LayoutContext) -> Option<String> {
    if !needs_abbr {
        return None;
    }
    let abbr = node.get_string("abbr").filter(|a| !a.is_empty());
    let Some(abbr) = abbr else {
        return Some(context.text("expressiongraph.noexpression", "Choose an expression.".into()));
    };
    let renderer = context.graph.renderer.as_deref().and(context.renderer);
    let available = expression_choices(context.project, node.kind.as_deref(), renderer).iter().any(|d| d.abbr == abbr);
    (!available).then(|| context.text("expressiongraph.unavailable", "Not available for this graph's renderer.".into()))
}

fn field_size(field: &FieldKind, context: &LayoutContext) -> (f32, f32) {
    match field {
        FieldKind::Number { text, .. } => ((context.width(text) + TEXT_BOX_PADDING).max(NUMBER_WIDTH), CONTROL_HEIGHT),
        FieldKind::Text { text, .. } => (context.width(text) + TEXT_BOX_PADDING, CONTROL_HEIGHT),
        FieldKind::Choice { options, .. } => (choice_width(options, context), CONTROL_HEIGHT),
        FieldKind::Expression { .. } => (PICKER_WIDTH, CONTROL_HEIGHT),
        FieldKind::Bool { .. } => (CONTROL_HEIGHT, CONTROL_HEIGHT),
        FieldKind::Slider { value, .. } => {
            let label = context.width(&slider_text(*value));
            (SLIDER_MIN_WIDTH.max(label), SLIDER_HEIGHT + TEXT_HEIGHT)
        }
    }
}

pub fn choice_width(options: &[&str], context: &LayoutContext) -> f32 {
    let widest = options.iter().map(|o| (context.text_width)(o)).fold(0.0, f32::max);
    widest.ceil() + CHOICE_PADDING
}

/// `slider.Value.ToString("0.##")`.
pub fn slider_text(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_string() } else { text.to_string() }
}

fn arrange(node: &UGraphNode, title: String, rows: &[Row], context: &LayoutContext) -> NodeLayout {
    let sizes: Vec<Option<(f32, f32)>> = rows.iter().map(|row| row.field.as_ref().map(|f| field_size(f, context))).collect();
    let output_width = |label: &str| context.width(label) + OUTPUT_DOT_MARGIN + DOT_SIZE / 2.0;

    // Columns 1 to 3; column 2 is the star column that takes any extra width.
    let mut columns = [0.0f32; 4];
    for (row, size) in rows.iter().zip(&sizes) {
        if let Some(label) = &row.label {
            columns[1] = columns[1].max(context.width(label) + LABEL_MARGIN);
        }
        if let Some((_, label)) = &row.output {
            columns[3] = columns[3].max(output_width(label));
        }
        if let (Some((width, _)), (2, 2)) = (size, row.span) {
            columns[2] = columns[2].max(width + FIELD_MARGIN_RIGHT);
        }
    }
    for (row, size) in rows.iter().zip(&sizes) {
        if let (Some((width, _)), (first, last)) = (size, row.span) {
            let spanned: f32 = columns[first..=last].iter().sum();
            columns[2] += (width + FIELD_MARGIN_RIGHT - spanned).max(0.0);
        }
    }
    let natural = BORDER + INPUT_COLUMN + columns[1] + columns[2] + columns[3] + BORDER;
    let width = natural.max(MIN_WIDTH).max(header_width(&title, context) + 2.0 * BORDER);
    columns[2] += width - natural;
    let column_x = [BORDER, BORDER + INPUT_COLUMN, BORDER + INPUT_COLUMN + columns[1], BORDER + INPUT_COLUMN + columns[1] + columns[2]];
    let right = width - BORDER;

    let mut layout = NodeLayout {
        id: node.id,
        x: node.x,
        y: node.y,
        width,
        height: 0.0,
        title,
        header: HeaderKind::Neutral,
        problem: None,
        labels: Vec::new(),
        fields: Vec::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
    };
    let mut top = body_top();
    for (row, size) in rows.iter().zip(&sizes) {
        let mut height: f32 = 0.0;
        if row.label.is_some() || row.output.is_some() {
            height = TEXT_HEIGHT;
        }
        if row.input.is_some() {
            height = height.max(DOT_SIZE);
        }
        if let Some((_, field_height)) = size {
            height = height.max(field_height + 2.0 * FIELD_MARGIN_Y);
        }
        let text_top = top + centered(height, TEXT_HEIGHT);
        let dot_center = top + centered(height, DOT_SIZE) + DOT_SIZE / 2.0;
        if let Some(port) = &row.input {
            layout.inputs.push(InputDot { port: port.clone(), center: (BORDER, dot_center) });
        }
        if let Some(label) = &row.label {
            layout.labels.push(Label { text: label.clone(), x: column_x[1], y: text_top });
        }
        if let Some((index, label)) = &row.output {
            let x = right - output_width(label);
            layout.labels.push(Label { text: label.clone(), x, y: text_top });
            layout.outputs.push(OutputDot { index: *index, center: (right, dot_center) });
        }
        if let (Some(field), Some((field_width, field_height))) = (&row.field, size) {
            let (first, last) = row.span;
            let span_right = if last == 3 { right } else { column_x[last + 1] };
            let available = span_right - column_x[first] - FIELD_MARGIN_RIGHT;
            let (x, w) = match field {
                FieldKind::Bool { .. } => (column_x[first], *field_width),
                FieldKind::Expression { .. } => (column_x[first] + centered(available, *field_width), *field_width),
                _ => (column_x[first], available),
            };
            let h = match field {
                FieldKind::Number { .. } | FieldKind::Text { .. } => height - 2.0 * FIELD_MARGIN_Y,
                _ => *field_height,
            };
            let y = top + FIELD_MARGIN_Y;
            layout.fields.push(Field { kind: field.clone(), rect: Rect::new(x, y, w, h) });
        }
        top += height;
    }
    layout.height = top + BODY_BOTTOM + BORDER;
    layout
}

/// Where Avalonia's layout rounding puts content of `content` height centred in `container`.
fn centered(container: f32, content: f32) -> f32 {
    ((container - content) / 2.0).round_ties_even()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_expression_graph::types::*;
    use openutau_expression_graph::UGraphLink;

    fn context<'a>(project: &'a UProject, graph: &'a UExpressionGraph) -> LayoutContext<'a> {
        // Seven pixels per character, about Segoe UI's 12 px average.
        LayoutContext {
            project,
            graph,
            renderer: None,
            text_width: &|text| text.chars().count() as f32 * 7.0,
            title_width: &|text| text.chars().count() as f32 * 7.0,
            strings: &|_| None,
        }
    }

    fn graph_with(nodes: Vec<UGraphNode>, links: Vec<UGraphLink>) -> UExpressionGraph {
        UExpressionGraph { id: "g".into(), renderer: Some("CLASSIC".into()), nodes, links, ..Default::default() }
    }

    #[test]
    fn a_pitch_node_is_one_output_over_its_source_choice() {
        let mut node = UGraphNode::new(1, PITCH_INPUT);
        node.set("source", "pitch_bend");
        let project = UProject::default();
        let graph = graph_with(vec![node.clone()], vec![]);

        let layout = layout_node(&node, &context(&project, &graph));

        assert_eq!(layout.height, 68.0);
        assert_eq!(layout.fields[0].rect.y, 42.0);
        assert_eq!(layout.fields[0].rect.x, 10.0);
        assert_eq!(layout.outputs[0].center, (layout.width - 1.0, 33.0));
    }

    #[test]
    fn a_narrow_node_keeps_the_minimum_width_with_its_output_on_the_right() {
        let a = UGraphNode::new(1, CONSTANT);
        let add = UGraphNode::new(2, ADD);
        let links = vec![
            UGraphLink { from: 1, to: 2, to_port: Some("a".into()), ..Default::default() },
            UGraphLink { from: 1, to: 2, to_port: Some("b".into()), ..Default::default() },
        ];
        let project = UProject::default();
        let graph = graph_with(vec![a, add.clone()], links);

        let layout = layout_node(&add, &context(&project, &graph));

        assert_eq!(layout.width, 80.0);
        assert_eq!(layout.inputs.len(), 2);
        assert!(layout.fields.is_empty());
        assert_eq!(layout.outputs[0].center.0, 79.0);
    }

    #[test]
    fn an_unlinked_port_shows_its_default_in_a_number_box() {
        let add = UGraphNode::new(2, ADD);
        let project = UProject::default();
        let graph = graph_with(vec![add.clone()], vec![]);

        let layout = layout_node(&add, &context(&project, &graph));

        let FieldKind::Number { text, allow_empty, .. } = &layout.fields[0].kind else {
            panic!("a number box");
        };
        assert_eq!(text, "0");
        assert!(!allow_empty);
        assert_eq!(layout.fields[0].rect.w, 48.0);
    }

    #[test]
    fn a_curve_input_without_an_expression_warns() {
        let node = UGraphNode::new(1, CURVE_INPUT);
        let project = UProject::default();
        let graph = graph_with(vec![node.clone()], vec![]);

        let layout = layout_node(&node, &context(&project, &graph));

        assert_eq!(layout.header, HeaderKind::Warning);
        assert_eq!(layout.problem.as_deref(), Some("Choose an expression."));
    }

    #[test]
    fn slider_values_drop_trailing_zeros() {
        assert_eq!(slider_text(100.0), "100");
        assert_eq!(slider_text(12.5), "12.5");
        assert_eq!(slider_text(0.333), "0.33");
    }
}
