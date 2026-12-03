//! `ExpressionGraphCanvas`: the view over the node layer, what a press lands on, the drags, and
//! the scene of links, nodes and the selection box. Avalonia scales both layers with one render
//! transform; here every coordinate and font size is scaled instead.

use gpui::{Corners, Rgba, SharedString};
use openutau_expression_graph::{node_type, UExpressionGraph, UGraphLink};

use super::layout::{
    slider_text, FieldKind, HeaderKind, NodeLayout, CORNER_RADIUS, DOT_SIZE, HEADER_HEIGHT, SLIDER_THUMB, TEXT_HEIGHT,
    TITLE_OFFSET,
};
use crate::views::dialogs::text_box::TextBox;
use crate::views::dialogs::widgets::{CHEVRON_OPACITY, CHEVRON_THICKNESS};
use crate::views::paint::{DrawOp, Rect};

pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 2.0;
/// How far a duplicate, or a paste without the pointer over the canvas, lands from the copied nodes.
pub const PASTE_OFFSET: f32 = 24.0;
/// A few pixels of jitter is still a click.
const DRAG_THRESHOLD: f32 = 3.0;
const FIT_MARGIN: f32 = 20.0;
const LINK_WIDTH: f32 = 2.0;
const MIN_BEND: f32 = 40.0;
/// `DashStyle(3, 2)`, in pen widths.
const DASH: (f32, f32) = (3.0, 2.0);
const BEZIER_STEPS: usize = 48;
/// The text of a field box, inside its 1 px border and the "4,1" padding.
const BOX_TEXT: (f32, f32) = (5.0, 2.0);
const COMBO_TEXT_LEFT: f32 = 4.0;
const CHEVRON: (f32, f32, f32) = (9.0, 14.0, 6.0);
/// The `ComboBox` template's chevron column, which cuts off the selected item's text.
const CHEVRON_COLUMN: f32 = 32.0;
const CARET_INSET_Y: f32 = 3.0;
const FOCUS_BORDER: f32 = 2.0;
const SLIDER_TRACK: (f32, f32) = (24.0, 2.0);
const SLIDER_THUMB_TOP: f32 = 15.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub offset: (f32, f32),
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, offset: (0.0, 0.0) }
    }
}

impl View {
    pub fn to_host(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x * self.zoom + self.offset.0, y * self.zoom + self.offset.1)
    }

    pub fn to_canvas(&self, (x, y): (f32, f32)) -> (f32, f32) {
        ((x - self.offset.0) / self.zoom, (y - self.offset.1) / self.zoom)
    }

    fn rect(&self, rect: Rect) -> Rect {
        let (x, y) = self.to_host((rect.x, rect.y));
        Rect::new(x, y, rect.w * self.zoom, rect.h * self.zoom)
    }

    /// Zooms to `value`, keeping the host point `at` still.
    pub fn zoom_at(&mut self, at: (f32, f32), value: f32) {
        let value = value.clamp(MIN_ZOOM, MAX_ZOOM);
        let under = self.to_canvas(at);
        self.zoom = value;
        self.offset = (at.0 - under.0 * value, at.1 - under.1 * value);
    }

    /// `FitAll`: every node in view, at no more than full size.
    pub fn fit(&mut self, nodes: &[Rect], (width, height): (f32, f32)) {
        let Some(first) = nodes.first() else {
            *self = View::default();
            return;
        };
        if width <= 0.0 || height <= 0.0 {
            *self = View::default();
            return;
        }
        let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x + first.w, first.y + first.h);
        for node in nodes {
            left = left.min(node.x);
            top = top.min(node.y);
            right = right.max(node.x + node.w);
            bottom = bottom.max(node.y + node.h);
        }
        let fitting = ((width - 2.0 * FIT_MARGIN) / (right - left)).min((height - 2.0 * FIT_MARGIN) / (bottom - top));
        self.zoom = fitting.clamp(MIN_ZOOM, 1.0);
        let center = ((left + right) / 2.0, (top + bottom) / 2.0);
        self.offset = (width / 2.0 - center.0 * self.zoom, height / 2.0 - center.1 * self.zoom);
    }
}

#[derive(Clone, Debug)]
pub enum Drag {
    None,
    /// A left click on the background, unlike a middle one, clears the selection.
    Pan { start: (f32, f32), pan_start: (f32, f32), clears: bool, moved: bool },
    /// The dragged nodes and where each started; `pressed` is the one under the pointer.
    Nodes { start: (f32, f32), pressed: i32, starts: Vec<(i32, f32, f32)>, moved: bool },
    Select { start: (f32, f32), current: (f32, f32) },
    Link { from: i32, output: usize, end: (f32, f32), detached: Option<UGraphLink> },
    Slider { node: i32, field: usize, value: f64, committed: f64, grab: Option<f32> },
}

/// What a press lands on, topmost first as Avalonia hit-tests.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    OutputDot { node: i32, output: usize },
    InputDot { node: i32, port: String },
    Field { node: i32, field: usize },
    Header { node: i32 },
    Body,
    Empty,
}

fn dot_rect((x, y): (f32, f32)) -> Rect {
    Rect::new(x - DOT_SIZE / 2.0, y - DOT_SIZE / 2.0, DOT_SIZE, DOT_SIZE)
}

pub fn hit_test(layouts: &[NodeLayout], (x, y): (f32, f32)) -> Hit {
    for node in layouts.iter().rev() {
        let local = (x - node.x, y - node.y);
        if let Some(dot) = node.outputs.iter().find(|d| dot_rect(d.center).contains(local.0, local.1)) {
            return Hit::OutputDot { node: node.id, output: dot.index };
        }
        if let Some(dot) = node.inputs.iter().find(|d| dot_rect(d.center).contains(local.0, local.1)) {
            return Hit::InputDot { node: node.id, port: dot.port.clone() };
        }
        if !node.bounds().contains(x, y) {
            continue;
        }
        if let Some(field) = node.fields.iter().position(|f| field_hit_rect(f).contains(local.0, local.1)) {
            return Hit::Field { node: node.id, field };
        }
        if node.header_bounds().contains(x, y) {
            return Hit::Header { node: node.id };
        }
        return Hit::Body;
    }
    Hit::Empty
}

/// A slider takes presses only on its own 50 px, not on the value label under it.
fn field_hit_rect(field: &super::layout::Field) -> Rect {
    match field.kind {
        FieldKind::Slider { .. } => Rect { h: super::layout::SLIDER_HEIGHT, ..field.rect },
        _ => field.rect,
    }
}

/// The input dot a dragged link lands on: within a dot's size of its centre.
pub fn input_dot_at(layouts: &[NodeLayout], (x, y): (f32, f32)) -> Option<(i32, String)> {
    layouts.iter().find_map(|node| {
        node.inputs.iter().find_map(|dot| {
            let (cx, cy) = (node.x + dot.center.0, node.y + dot.center.1);
            ((x - cx).abs() <= DOT_SIZE && (y - cy).abs() <= DOT_SIZE).then(|| (node.id, dot.port.clone()))
        })
    })
}

pub fn moved_past_threshold(start: (f32, f32), now: (f32, f32)) -> bool {
    (now.0 - start.0).abs() > DRAG_THRESHOLD || (now.1 - start.1).abs() > DRAG_THRESHOLD
}

/// The output a link leaves, by index.
pub fn output_index_of(graph: &UExpressionGraph, link: &UGraphLink) -> usize {
    graph
        .nodes
        .iter()
        .find(|n| n.id == link.from)
        .and_then(|n| node_type(n.kind.as_deref()))
        .and_then(|t| t.output_index(link.from_port.as_deref()))
        .unwrap_or(0)
}

/// The slider value at a canvas x, for a track starting at `left` and `width` wide.
pub fn slider_value_at(x: f32, left: f32, width: f32, (minimum, maximum): (f64, f64)) -> f64 {
    let travel = width - SLIDER_THUMB;
    if travel <= 0.0 {
        return minimum;
    }
    let fraction = ((x - left - SLIDER_THUMB / 2.0) / travel).clamp(0.0, 1.0) as f64;
    minimum + fraction * (maximum - minimum)
}

pub fn slider_thumb_left(value: f64, width: f32, (minimum, maximum): (f64, f64)) -> f32 {
    let fraction = if maximum > minimum { ((value - minimum) / (maximum - minimum)).clamp(0.0, 1.0) } else { 0.0 };
    ((width - SLIDER_THUMB) as f64 * fraction) as f32
}

/// One thing to paint, in host coordinates.
pub enum Op {
    Draw(DrawOp),
    Text { x: f32, y: f32, text: SharedString, size: f32, color: Rgba, semibold: bool, clip: Option<Rect> },
}

pub struct SceneColors {
    pub background: Rgba,
    pub foreground: Rgba,
    pub foreground_secondary: Rgba,
    pub node_border: Rgba,
    pub selected_border: Rgba,
    pub neutral_header: Rgba,
    pub output_header: Rgba,
    pub warning_header: Rgba,
    pub field_border: Rgba,
    pub focus_border: Rgba,
    pub check: Rgba,
    pub slider_track: Rgba,
    pub marquee_stroke: Rgba,
    pub marquee_fill: Rgba,
}

/// The field being typed into: its node and field index, and the box.
pub struct EditedField<'a> {
    pub node: i32,
    pub field: usize,
    pub text_box: &'a TextBox,
}

pub struct Scene<'a> {
    pub view: View,
    pub colors: &'a SceneColors,
    pub selection: &'a [i32],
    /// The width of 12 px text.
    pub measure: &'a dyn Fn(&str) -> f32,
}

impl Scene<'_> {
    fn quad(&self, ops: &mut Vec<Op>, rect: Rect, color: Rgba, radius: Corners<f32>, border: Option<(f32, Rgba)>) {
        ops.push(Op::Draw(DrawOp::Quad { rect, color, radius, border }));
    }

    fn text(&self, ops: &mut Vec<Op>, at: (f32, f32), text: &str, color: Rgba, semibold: bool) {
        self.clipped_text(ops, at, text, color, semibold, None);
    }

    fn clipped_text(&self, ops: &mut Vec<Op>, at: (f32, f32), text: &str, color: Rgba, semibold: bool, clip: Option<Rect>) {
        let (x, y) = self.view.to_host(at);
        let size = crate::views::dialogs::widgets::FONT_SIZE * self.view.zoom;
        let clip = clip.map(|r| self.view.rect(r));
        ops.push(Op::Text { x, y, text: text.to_string().into(), size, color, semibold, clip });
    }

    pub fn links(&self, ops: &mut Vec<Op>, graph: &UExpressionGraph, layouts: &[NodeLayout], pending: Option<(i32, usize, (f32, f32))>) {
        let output_center = |node: i32, output: usize| {
            let layout = layouts.iter().find(|l| l.id == node)?;
            let dot = layout.outputs.iter().find(|d| d.index == output)?;
            Some((layout.x + dot.center.0, layout.y + dot.center.1))
        };
        let input_center = |node: i32, port: &str| {
            let layout = layouts.iter().find(|l| l.id == node)?;
            let dot = layout.inputs.iter().find(|d| d.port == port)?;
            Some((layout.x + dot.center.0, layout.y + dot.center.1))
        };
        for link in &graph.links {
            let ends = output_center(link.from, output_index_of(graph, link))
                .zip(link.to_port.as_deref().and_then(|port| input_center(link.to, port)));
            if let Some((a, b)) = ends {
                self.link(ops, a, b, false);
            }
        }
        if let Some((from, output, end)) = pending {
            if let Some(start) = output_center(from, output) {
                self.link(ops, start, end, true);
            }
        }
    }

    fn link(&self, ops: &mut Vec<Op>, a: (f32, f32), b: (f32, f32), dashed: bool) {
        let bend = MIN_BEND.max((b.0 - a.0).abs() / 2.0);
        let points: Vec<(f32, f32)> = (0..=BEZIER_STEPS)
            .map(|i| {
                let t = i as f32 / BEZIER_STEPS as f32;
                let u = 1.0 - t;
                let (c1, c2) = ((a.0 + bend, a.1), (b.0 - bend, b.1));
                let x = u * u * u * a.0 + 3.0 * u * u * t * c1.0 + 3.0 * u * t * t * c2.0 + t * t * t * b.0;
                let y = u * u * u * a.1 + 3.0 * u * u * t * c1.1 + 3.0 * u * t * t * c2.1 + t * t * t * b.1;
                self.view.to_host((x, y))
            })
            .collect();
        let width = LINK_WIDTH * self.view.zoom;
        let color = self.colors.foreground_secondary;
        if !dashed {
            ops.push(Op::Draw(DrawOp::Polyline { points, width, color }));
            return;
        }
        for dash in dashes(&points, DASH.0 * width, DASH.1 * width) {
            ops.push(Op::Draw(DrawOp::Polyline { points: dash, width, color }));
        }
    }

    pub fn node(&self, ops: &mut Vec<Op>, node: &NodeLayout, edited: Option<&EditedField>) {
        let colors = self.colors;
        let zoom = self.view.zoom;
        let bounds = self.view.rect(node.bounds());
        let border = if self.selection.contains(&node.id) { colors.selected_border } else { colors.node_border };
        self.quad(ops, bounds, colors.background, Corners::all(CORNER_RADIUS * zoom), Some((zoom, border)));
        let header_color = match node.header {
            HeaderKind::Neutral => colors.neutral_header,
            HeaderKind::Output => colors.output_header,
            HeaderKind::Warning => colors.warning_header,
        };
        let header = self.view.rect(Rect::new(node.x + 1.0, node.y + 1.0, node.width - 2.0, HEADER_HEIGHT));
        let top_corners = Corners { top_left: CORNER_RADIUS * zoom, top_right: CORNER_RADIUS * zoom, ..Default::default() };
        if header_color.a > 0.0 {
            self.quad(ops, header, header_color, top_corners, None);
        }
        self.text(ops, (node.x + TITLE_OFFSET.0, node.y + TITLE_OFFSET.1), &node.title, colors.foreground, true);
        for label in &node.labels {
            self.text(ops, (node.x + label.x, node.y + label.y), &label.text, colors.foreground, false);
        }
        for (index, field) in node.fields.iter().enumerate() {
            let typing = edited.filter(|e| e.node == node.id && e.field == index).map(|e| e.text_box);
            self.field(ops, node, field, typing);
        }
        let dots = node.inputs.iter().map(|d| d.center).chain(node.outputs.iter().map(|d| d.center));
        for center in dots {
            let rect = self.view.rect(dot_rect((node.x + center.0, node.y + center.1)));
            self.quad(ops, rect, colors.foreground_secondary, Corners::all(DOT_SIZE / 2.0 * zoom), None);
        }
    }

    fn field(&self, ops: &mut Vec<Op>, node: &NodeLayout, field: &super::layout::Field, typing: Option<&TextBox>) {
        let colors = self.colors;
        let zoom = self.view.zoom;
        let local = Rect::new(node.x + field.rect.x, node.y + field.rect.y, field.rect.w, field.rect.h);
        let rect = self.view.rect(local);
        let boxed = |border: Rgba, width: f32| Some((width * zoom, border));
        match &field.kind {
            FieldKind::Number { text, .. } | FieldKind::Text { text, .. } => match typing {
                Some(text_box) => self.typing_box(ops, local, text_box),
                None => {
                    self.quad(ops, rect, colors.background, Corners::default(), boxed(colors.field_border, 1.0));
                    self.text(ops, (local.x + BOX_TEXT.0, local.y + BOX_TEXT.1), text, colors.foreground, false);
                }
            },
            FieldKind::Choice { selected, .. } => self.combo(ops, local, selected),
            FieldKind::Expression { choices, selected, .. } => {
                let text = selected.and_then(|i| choices.get(i)).map_or("", |c| c.label.as_str());
                self.combo(ops, local, text);
            }
            FieldKind::Bool { checked: false, .. } => {
                self.quad(ops, rect, colors.background, Corners::default(), boxed(colors.field_border, 1.0));
            }
            FieldKind::Bool { checked: true, .. } => {
                self.quad(ops, rect, colors.check, Corners::default(), None);
                let mark = [(5.0, 10.0), (8.5, 13.5), (15.0, 6.5)].map(|(x, y)| self.view.to_host((local.x + x, local.y + y)));
                ops.push(Op::Draw(DrawOp::Polyline { points: mark.to_vec(), width: 1.2 * zoom, color: crate::theme::white() }));
            }
            FieldKind::Slider { parameter, value } => {
                let range = (parameter.minimum, parameter.maximum);
                let thumb_left = slider_thumb_left(*value, local.w, range);
                let (track_top, track_height) = SLIDER_TRACK;
                let track = Rect::new(local.x, local.y + track_top, local.w, track_height);
                self.quad(ops, self.view.rect(track), colors.slider_track, Corners::default(), None);
                let filled = Rect { w: thumb_left + SLIDER_THUMB / 2.0, ..track };
                self.quad(ops, self.view.rect(filled), colors.check, Corners::default(), None);
                let thumb = Rect::new(local.x + thumb_left, local.y + SLIDER_THUMB_TOP, SLIDER_THUMB, SLIDER_THUMB);
                self.quad(ops, self.view.rect(thumb), colors.check, Corners::all(SLIDER_THUMB / 2.0 * zoom), None);
                let label_top = local.y + super::layout::SLIDER_HEIGHT;
                self.text(ops, (local.x, label_top), &slider_text(*value), colors.foreground, false);
            }
        }
    }

    fn combo(&self, ops: &mut Vec<Op>, local: Rect, text: &str) {
        let colors = self.colors;
        let zoom = self.view.zoom;
        let rect = self.view.rect(local);
        self.quad(ops, rect, colors.background, Corners::default(), Some((zoom, colors.field_border)));
        let text_top = local.y + ((local.h - 2.0 - TEXT_HEIGHT) / 2.0).round_ties_even();
        let content = Rect::new(local.x, local.y, local.w - CHEVRON_COLUMN, local.h);
        self.clipped_text(ops, (local.x + COMBO_TEXT_LEFT, text_top), text, colors.foreground, false, Some(content));
        let (right, width, top) = CHEVRON;
        let left = local.x + local.w - right - width;
        let points = [(1.0, 0.5), (7.0, 6.5), (13.0, 0.5)].map(|(x, y)| self.view.to_host((left + x, local.y + top + y)));
        let color = crate::theme::with_opacity(colors.foreground, CHEVRON_OPACITY);
        ops.push(Op::Draw(DrawOp::Polyline { points: points.to_vec(), width: CHEVRON_THICKNESS * zoom, color }));
    }

    fn typing_box(&self, ops: &mut Vec<Op>, local: Rect, text_box: &TextBox) {
        let colors = self.colors;
        let zoom = self.view.zoom;
        let rect = self.view.rect(local);
        self.quad(ops, rect, colors.background, Corners::default(), None);
        let text_at = (local.x + BOX_TEXT.0, local.y + BOX_TEXT.1);
        let text = &text_box.text;
        let (start, end) = text_box.selection();
        let line = (local.y + CARET_INSET_Y, local.h - 2.0 * CARET_INSET_Y);
        self.text(ops, text_at, text, colors.foreground, false);
        if start != end {
            let x = text_at.0 + (self.measure)(&text[..start]);
            let selected = Rect::new(x, line.0, (self.measure)(&text[start..end]), line.1);
            self.quad(ops, self.view.rect(selected), colors.focus_border, Corners::default(), None);
            self.text(ops, (x, text_at.1), &text[start..end], crate::theme::white(), false);
        } else {
            let x = (text_at.0 + (self.measure)(&text[..text_box.caret()])).round();
            self.quad(ops, self.view.rect(Rect::new(x, line.0, 1.0, line.1)), colors.foreground, Corners::default(), None);
        }
        let border = Rgba { a: 0.0, ..colors.background };
        self.quad(ops, rect, border, Corners::default(), Some((FOCUS_BORDER * zoom, colors.focus_border)));
    }

    pub fn marquee(&self, ops: &mut Vec<Op>, a: (f32, f32), b: (f32, f32)) {
        let rect = Rect::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs());
        self.quad(ops, rect, self.colors.marquee_fill, Corners::default(), Some((1.0, self.colors.marquee_stroke)));
    }
}

/// Splits a polyline into dashes `on` long with `off` gaps.
fn dashes(points: &[(f32, f32)], on: f32, off: f32) -> Vec<Vec<(f32, f32)>> {
    let mut result = Vec::new();
    let mut current: Vec<(f32, f32)> = points.first().map(|&p| vec![p]).unwrap_or_default();
    let mut drawing = true;
    let mut left = on;
    for pair in points.windows(2) {
        let (mut a, b) = (pair[0], pair[1]);
        let mut length = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        while length > left {
            let t = left / length;
            let cut = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            if drawing {
                current.push(cut);
                result.push(std::mem::take(&mut current));
            } else {
                current = vec![cut];
            }
            drawing = !drawing;
            length -= left;
            a = cut;
            left = if drawing { on } else { off };
        }
        left -= length;
        if drawing {
            current.push(b);
        }
    }
    if drawing && current.len() > 1 {
        result.push(current);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_still() {
        let mut view = View::default();

        view.zoom_at((100.0, 50.0), 2.0);

        assert_eq!(view.to_canvas((100.0, 50.0)), (100.0, 50.0));
        assert_eq!(view.to_host((0.0, 0.0)), (-100.0, -50.0));
    }

    #[test]
    fn zoom_stops_at_its_limits() {
        let mut view = View::default();

        view.zoom_at((0.0, 0.0), 10.0);

        assert_eq!(view.zoom, 2.0);
    }

    #[test]
    fn fitting_never_enlarges_past_full_size() {
        let mut view = View::default();

        view.fit(&[Rect::new(0.0, 0.0, 100.0, 50.0)], (760.0, 550.0));

        assert_eq!(view.zoom, 1.0);
        assert_eq!(view.offset, (330.0, 250.0));
    }

    #[test]
    fn a_dashed_line_alternates_six_on_and_four_off() {
        let line = [(0.0, 0.0), (20.0, 0.0)];

        let dashes = dashes(&line, 6.0, 4.0);

        assert_eq!(dashes, vec![vec![(0.0, 0.0), (6.0, 0.0)], vec![(10.0, 0.0), (16.0, 0.0)]]);
    }

    #[test]
    fn a_link_drops_onto_a_dot_within_its_size() {
        let node = NodeLayout {
            id: 3,
            x: 100.0,
            y: 100.0,
            width: 80.0,
            height: 50.0,
            title: String::new(),
            header: HeaderKind::Neutral,
            problem: None,
            labels: vec![],
            fields: vec![],
            inputs: vec![super::super::layout::InputDot { port: "a".into(), center: (1.0, 30.0) }],
            outputs: vec![],
        };

        assert_eq!(input_dot_at(std::slice::from_ref(&node), (109.0, 138.0)), Some((3, "a".to_string())));
        assert_eq!(input_dot_at(&[node], (113.0, 130.0)), None);
    }
}
