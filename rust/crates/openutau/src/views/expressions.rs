//! The expressions row of PianoRoll.axaml: the `ExpSelector` column with its settings button,
//! the curve tool `ListBox`, and the secondary and primary `ExpressionCanvas` for curves.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::Rgba;
use openutau_core::ustx::masked_curve::MASKED_CURVE_INTERVAL;
use openutau_core::ustx::{CurveSelection, NoteId, UCurve, UExpressionDescriptor, UExpressionType, UProject, UVoicePart};
use openutau_render::RenderPhrase;

use crate::piano_roll_icons::{self as glyphs, Glyph};
use crate::theme::Theme;
use crate::views::paint::{DrawList, DrawOp, Layer, Rect};
use crate::views::pitch_draw;

const SELECTOR_SIZE: (f32, f32) = (60.0, 22.0);
const SELECTOR_COUNT: usize = 10;
/// The selectors' `ScrollViewer` leaves the last 24 px row to the settings button.
const SETTINGS_ROW: f32 = 24.0;
const NAME_RIGHT: f32 = 56.0;
const NAME_TOP: f32 = 3.0;
const NAME_SIZE: f32 = 12.0;
/// ComboBox `DropDownGlyph`: its path, fitted Uniform into a 12x12 box at x 4, centred.
const GLYPH_POINTS: [(f32, f32); 6] = [(1939.0, 486.0), (2029.0, 576.0), (1024.0, 1581.0), (19.0, 576.0), (109.0, 486.0), (1024.0, 1401.0)];
const GLYPH_BOX: (f32, f32, f32) = (4.0, 5.0, 12.0);
/// The selector's `ComboBox`: 20 px wide, 4 px down by the `ComboBox` style's margin.
const COMBO_WIDTH: f32 = 20.0;
const COMBO_MARGIN_TOP: f32 = 4.0;
/// `ComboBoxItem`: 20 high, `Padding="8,2"`, at least 60 wide, 12 px text.
const DROPDOWN_ITEM_HEIGHT: f32 = 20.0;
const DROPDOWN_ITEM_PADDING: f32 = 8.0;
const DROPDOWN_ITEM_PADDING_TOP: f32 = 2.0;
const DROPDOWN_MIN_WIDTH: f32 = 60.0;
const DROPDOWN_FONT_SIZE: f32 = 12.0;
const DROPDOWN_MAX_HEIGHT: f32 = 330.0;
const DROPDOWN_BORDER: f32 = 1.0;
const TOOL_PADDING: f32 = 2.0;
const TOOL_SIZE: f32 = 20.0;
/// The secondary `ExpressionCanvas` has `Opacity="0.2"`.
const SECONDARY_OPACITY: f32 = 0.2;
const DASH: f32 = 4.0;
/// `ExpressionCanvas` draws a beat beyond both sides of the view.
const MARGIN_TICKS: f64 = 480.0;

pub const CURVE_TOOLS: [&Glyph; 8] = [
    &glyphs::CURSOR,
    &glyphs::PEN,
    &glyphs::PITCH_LINE,
    &glyphs::ERASER,
    &glyphs::VERTICAL_STRETCH,
    &glyphs::HORIZONTAL_STRETCH,
    &glyphs::VERTICAL_SHIFT,
    &glyphs::HORIZONTAL_SHIFT,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DisplayMode {
    Visible,
    Shadow,
    Hidden,
}

fn display_mode(project: &UProject, index: usize) -> DisplayMode {
    if index as i32 == project.exp_primary {
        DisplayMode::Visible
    } else if index as i32 == project.exp_secondary {
        DisplayMode::Shadow
    } else {
        DisplayMode::Hidden
    }
}

/// `ExpSelectorViewModel.SetExp`: the stored abbreviation, else the descriptor at the index.
fn selector_abbr(project: &UProject, index: usize) -> Option<&str> {
    let stored = project.exp_selectors.get(index).map(String::as_str);
    match stored {
        Some(abbr) if project.expressions.contains_key(abbr) => Some(abbr),
        _ => project.expressions.keys().nth(index).map(String::as_str),
    }
}

/// `NotesViewModel.PrimaryKey`: the expression the primary canvas shows and edits.
pub fn primary_abbr(project: &UProject) -> Option<&str> {
    usize::try_from(project.exp_primary).ok().and_then(|index| selector_abbr(project, index))
}

/// The selector row at the point, and whether the point is on its 20 px `ComboBox`.
fn selector_row_at(column: Rect, x: f32, y: f32) -> Option<(usize, bool)> {
    let selector_area = Rect::new(column.x, column.y, SELECTOR_SIZE.0, column.h - SETTINGS_ROW);
    if !selector_area.contains(x, y) {
        return None;
    }
    let index = ((y - column.y) / SELECTOR_SIZE.1) as usize;
    (index < SELECTOR_COUNT).then_some((index, x < column.x + COMBO_WIDTH))
}

/// The selector whose name `TextBlock` is at the point: the row right of the `ComboBox`.
pub fn selector_at(column: Rect, x: f32, y: f32) -> Option<usize> {
    selector_row_at(column, x, y).filter(|&(_, on_combo)| !on_combo).map(|(index, _)| index)
}

/// The selector whose `ComboBox`, the drop-down glyph, is at the point.
pub fn combo_at(column: Rect, x: f32, y: f32) -> Option<usize> {
    selector_row_at(column, x, y).filter(|&(_, on_combo)| on_combo).map(|(index, _)| index)
}

/// The `ComboBox` items: every expression of the project, as `UExpressionDescriptor.ToString`.
pub fn dropdown_labels(project: &UProject) -> Vec<String> {
    project.expressions.values().map(|d| format!("{}: {}", d.abbr.to_uppercase(), d.name)).collect()
}

/// `ExpSelectorViewModel.SelectionChanged`: the selector shows the expression at `item` of the
/// list, and becomes the visible one.
pub fn choose(project: &mut UProject, selector: usize, item: usize) {
    let Some(abbr) = project.expressions.keys().nth(item).cloned() else {
        return;
    };
    if let Some(stored) = project.exp_selectors.get_mut(selector) {
        *stored = abbr;
    }
    select(project, selector);
}

/// The open drop-down of a selector's `ComboBox`: a `WrapPanel` of columns of 20 px items, at
/// most 330 px high, opening upwards from the top of the `ComboBox` (`PlacementAnchor="Top"`,
/// `PlacementGravity="TopRight"`), or downwards where it does not fit above.
pub struct Dropdown {
    pub rect: Rect,
    rows: usize,
    /// Each `WrapPanel` column is as wide as its widest item.
    column_widths: Vec<f32>,
    count: usize,
}

impl Dropdown {
    pub fn new(column: Rect, selector: usize, labels: &[String], measure: &dyn Fn(&str, f32) -> f32) -> Self {
        let max_rows = (DROPDOWN_MAX_HEIGHT / DROPDOWN_ITEM_HEIGHT) as usize;
        let rows = labels.len().clamp(1, max_rows);
        let item_width = |label: &String| (measure(label, DROPDOWN_FONT_SIZE) + 2.0 * DROPDOWN_ITEM_PADDING).ceil().max(DROPDOWN_MIN_WIDTH);
        let column_widths: Vec<f32> = labels.chunks(rows).map(|items| items.iter().map(item_width).fold(0.0, f32::max)).collect();
        let width = column_widths.iter().sum::<f32>().max(DROPDOWN_MIN_WIDTH);
        let height = rows as f32 * DROPDOWN_ITEM_HEIGHT;
        let combo_top = column.y + selector as f32 * SELECTOR_SIZE.1 + COMBO_MARGIN_TOP;
        // Measured on the reference: the drop-down ends 1 px above the selector's row.
        let above = combo_top - COMBO_MARGIN_TOP - 1.0 - height;
        let top = if above >= 0.0 { above } else { combo_top + SELECTOR_SIZE.1 - 1.0 };
        let rect = Rect::new(column.x + COMBO_WIDTH / 2.0, top, width, height);
        Dropdown { rect, rows, column_widths, count: labels.len() }
    }

    fn item_rect(&self, index: usize) -> Rect {
        let (column, row) = (index / self.rows, index % self.rows);
        let left: f32 = self.column_widths[..column].iter().sum();
        Rect::new(self.rect.x + left, self.rect.y + row as f32 * DROPDOWN_ITEM_HEIGHT, self.column_widths[column], DROPDOWN_ITEM_HEIGHT)
    }

    pub fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.count).find(|&index| self.item_rect(index).contains(x, y))
    }

    /// The items centred in their columns; the selected one on `SelectedTrackAccentLightBrushSemi`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        list: &mut DrawList,
        labels: &[String],
        selected: Option<usize>,
        hovered: Option<usize>,
        selected_background: Rgba,
        theme: &Theme,
        measure: &dyn Fn(&str, f32) -> f32,
    ) {
        // Fluent's `ComboBoxDropDownBackground` and `ComboBoxDropDownBorderBrush`, which the
        // app's theme does not override, as measured on the original.
        let gray = |v: f32| Rgba { r: v / 255.0, g: v / 255.0, b: v / 255.0, a: 1.0 };
        let (background, border) = if theme.is_dark_mode { (gray(43.0), gray(14.0)) } else { (gray(255.0), gray(196.0)) };
        let mut layer = Layer::default();
        layer.rect(self.rect, background);
        for (index, label) in labels.iter().enumerate() {
            let item = self.item_rect(index);
            if selected == Some(index) {
                layer.rect(item, selected_background);
            } else if hovered == Some(index) {
                layer.rect(item, theme.background_pointer_over);
            }
            let text_x = item.x + ((item.w - measure(label, DROPDOWN_FONT_SIZE)) / 2.0).round();
            let text_y = item.y + DROPDOWN_ITEM_PADDING_TOP + ((DROPDOWN_ITEM_HEIGHT - DROPDOWN_ITEM_PADDING_TOP * 2.0 - crate::theme::line_height(DROPDOWN_FONT_SIZE)) / 2.0).round();
            layer.text(text_x, text_y, label.clone(), DROPDOWN_FONT_SIZE, theme.foreground);
        }
        // The popup's border lies over the edges of the items.
        let transparent = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
        layer.bordered(self.rect, transparent, 0.0, DROPDOWN_BORDER, border);
        list.layers.push(layer);
    }
}

/// The index in the expression list of the expression a selector shows.
pub fn selector_item(project: &UProject, selector: usize) -> Option<usize> {
    let abbr = selector_abbr(project, selector)?;
    project.expressions.keys().position(|key| key == abbr)
}

/// `ExpSelectorViewModel.OnSelected(store)`. This port derives the selectors' display modes
/// from the stored indices, so the keyboard's `SelectExp` stores them too, and selecting the
/// visible one again keeps the shadow it shows.
pub fn select(project: &mut UProject, index: usize) {
    if project.exp_primary == index as i32 {
        return;
    }
    project.exp_secondary = project.exp_primary;
    project.exp_primary = index as i32;
}

pub fn paint_selectors(list: &mut DrawList, column: Rect, project: &UProject, theme: &Theme, measure: &dyn Fn(&str, f32) -> f32) {
    let selector_area = Rect::new(column.x, column.y, column.w, column.h - SETTINGS_ROW);
    let mut selectors = Layer::clipped(selector_area);
    for index in 0..SELECTOR_COUNT {
        let rect = Rect::new(selector_area.x, selector_area.y + index as f32 * SELECTOR_SIZE.1, SELECTOR_SIZE.0, SELECTOR_SIZE.1);
        let palette = &theme.palette;
        // `ThemeManager` swaps the white and black key brushes of the selectors in dark mode.
        let (active, inactive) = if theme.is_dark_mode {
            ((palette.white_key, palette.white_key_name), (palette.black_key, palette.black_key_name))
        } else {
            ((palette.black_key, palette.black_key_name), (palette.white_key, palette.white_key_name))
        };
        let (background, name_color) = match display_mode(project, index) {
            DisplayMode::Visible => active,
            DisplayMode::Shadow => (palette.center_key, palette.center_key_name),
            DisplayMode::Hidden => inactive,
        };
        selectors.h_gradient(rect, background);
        selectors.ops.push(DrawOp::Polygon { points: drop_down_glyph(rect), color: name_color });
        if let Some(abbr) = selector_abbr(project, index) {
            let name = abbr.to_uppercase();
            let x = rect.x + NAME_RIGHT - measure(&name, NAME_SIZE);
            selectors.text(x, rect.y + NAME_TOP, name, NAME_SIZE, name_color);
        }
    }
    list.layers.push(selectors);
    let mut settings = Layer::default();
    settings.ops.push(DrawOp::Svg { rect: settings_gear_rect(column), path: glyphs::EXP_SETTINGS.path(), color: theme.neutral_accent });
    list.layers.push(settings);
}

fn drop_down_glyph(rect: Rect) -> Vec<(f32, f32)> {
    let (left, top, size) = GLYPH_BOX;
    let scale = size / (2029.0 - 19.0);
    let height = (1581.0 - 486.0) * scale;
    let y0 = rect.y + top + (size - height) / 2.0;
    GLYPH_POINTS.iter().map(|(x, y)| (rect.x + left + (x - 19.0) * scale, y0 + (y - 486.0) * scale)).collect()
}

/// The 24x24 gear in the 20x20 `Button` at the bottom right of the column, scaled by 0.75
/// about its centre and moved 1 px down.
fn settings_gear_rect(column: Rect) -> Rect {
    let size = glyphs::SIZE;
    let center = (column.x + column.w - 10.0, column.y + column.h - 10.0 + 1.0);
    Rect::new(center.0 - size / 2.0, center.1 - size / 2.0, size, size)
}

pub fn paint_curve_tools(layer: &mut Layer, area: Rect, selected: usize, theme: &Theme) {
    let list = Rect::new(area.x, area.y, 2.0 * TOOL_PADDING + TOOL_SIZE * CURVE_TOOLS.len() as f32, 2.0 * TOOL_PADDING + TOOL_SIZE);
    layer.rect(list, theme.background);
    for (index, glyph) in CURVE_TOOLS.iter().enumerate() {
        let item = curve_tool_rect(area, index);
        if index == selected {
            layer.rect(item, theme.neutral_accent_semi);
        }
        let icon = Rect::new(item.x + 1.0, item.y + 1.0, glyphs::SIZE, glyphs::SIZE);
        layer.ops.push(DrawOp::Svg { rect: icon, path: glyph.path(), color: theme.foreground });
    }
}

pub fn curve_tool_rect(area: Rect, index: usize) -> Rect {
    Rect::new(area.x + TOOL_PADDING + index as f32 * TOOL_SIZE, area.y + TOOL_PADDING, TOOL_SIZE, TOOL_SIZE)
}

pub struct CurveView {
    pub tick_offset: f64,
    pub tick_width: f64,
}

impl CurveView {
    fn x(&self, tick: f64) -> f32 {
        ((tick - self.tick_offset) * self.tick_width) as f32
    }
}

/// What both `ExpressionCanvas`es draw from.
pub struct CurveScene<'a> {
    pub project: &'a UProject,
    pub part: &'a UVoicePart,
    pub view: CurveView,
    pub selection: &'a CurveSelection,
    pub selected_notes: &'a [NoteId],
    /// The part's `renderPhrases`, for the values the expression graph drives.
    pub phrases: &'a [Arc<RenderPhrase>],
    pub theme: &'a Theme,
    pub measure: &'a dyn Fn(&str, f32) -> f32,
}

/// The secondary canvas, then the primary one over it.
pub fn paint_curves(layer: &mut Layer, area: Rect, scene: &CurveScene) {
    let project = scene.project;
    let Some(track) = project.tracks.get(scene.part.track_no) else {
        return;
    };
    let key = |index: i32| usize::try_from(index).ok().and_then(|index| selector_abbr(project, index));
    let primary = key(project.exp_primary);
    let secondary = key(project.exp_secondary).filter(|abbr| Some(*abbr) != primary);
    for (abbr, shadow) in [(secondary, true), (primary, false)] {
        let Some(descriptor) = abbr.and_then(|abbr| track.try_get_exp_descriptor(&project.expressions, abbr)) else {
            continue;
        };
        if descriptor.max <= descriptor.min {
            continue;
        }
        let canvas = Canvas { area, scene, descriptor, shadow };
        match descriptor.kind {
            UExpressionType::MaskedCurve => {
                let color = canvas.faded(scene.theme.accent1);
                paint_masked_curve(layer, area, scene.part, descriptor, &scene.view, canvas.tick_range(), color);
            }
            UExpressionType::Curve => paint_curve(layer, &canvas),
            UExpressionType::Numerical | UExpressionType::Options => paint_phoneme_expressions(layer, &canvas),
        }
    }
}

/// One `ExpressionCanvas`: the secondary one is a shadow at `Opacity="0.2"`, without the rendered
/// curve (`ShowRealCurve="False"`). It keeps the default `DisplayMode="Visible"`, so it draws in
/// the accents and labels the options like the primary one.
struct Canvas<'a> {
    area: Rect,
    scene: &'a CurveScene<'a>,
    descriptor: &'a UExpressionDescriptor,
    shadow: bool,
}

impl Canvas<'_> {
    fn faded(&self, mut color: Rgba) -> Rgba {
        if self.shadow {
            color.a *= SECONDARY_OPACITY;
        }
        color
    }

    /// `TickOffset - 480` to `TickOffset + Bounds.Width / TickWidth + 480`.
    fn tick_range(&self) -> (f64, f64) {
        let view = &self.scene.view;
        (view.tick_offset - MARGIN_TICKS, view.tick_offset + self.area.w as f64 / view.tick_width + MARGIN_TICKS)
    }

    /// The canvas y of a value, from `Bounds.Height` at `min` to 0 at `max`.
    fn value_y(&self, value: f32) -> f32 {
        let d = self.descriptor;
        self.area.h - self.area.h * (value - d.min) / (d.max - d.min)
    }

    fn at(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (self.area.x + x, self.area.y + y)
    }

    /// `DrivenPen`: `FinalPitchBrush`, 1.5 thick, dashed 3, 2 of the thickness.
    fn driven_line(&self, layer: &mut Layer, points: &[(f32, f32)]) {
        let points: Vec<(f64, f64)> = points.iter().map(|&p| self.at(p)).map(|(x, y)| (x as f64, y as f64)).collect();
        let color = self.faded(self.scene.theme.palette.final_pitch);
        for dash in pitch_draw::dashes(&points, 4.5, 3.0) {
            layer.polyline(dash.into_iter().map(|(x, y)| (x as f32, y as f32)).collect(), 1.5, color);
        }
    }
}

/// `ExpressionCanvas.DrawMaskedCurve`: a 3 px line along each run; nothing where the curve has no
/// value.
fn paint_masked_curve(
    layer: &mut Layer,
    area: Rect,
    part: &UVoicePart,
    descriptor: &UExpressionDescriptor,
    view: &CurveView,
    (left_tick, right_tick): (f64, f64),
    color: Rgba,
) {
    let Some(curve) = part.masked_curves.iter().find(|curve| curve.abbr == descriptor.abbr) else {
        return;
    };
    let interval = MASKED_CURVE_INTERVAL as f64;
    let range = descriptor.max - descriptor.min;
    for run in curve.runs.iter().filter(|run| run.end() as f64 >= left_tick && run.x as f64 <= right_tick) {
        let mut points: Vec<(f32, f32)> = run
            .ys
            .iter()
            .enumerate()
            .map(|(index, &value)| (run.x + index as i32 * MASKED_CURVE_INTERVAL, value))
            .filter(|&(tick, _)| left_tick - interval <= tick as f64 && tick as f64 <= right_tick + interval)
            .map(|(tick, value)| (area.x + view.x(tick as f64), area.y + area.h - area.h * (value - descriptor.min) / range))
            .collect();
        if let [(x, y)] = points[..] {
            points.push((x + 1.0, y));
        }
        if points.len() > 1 {
            layer.ops.push(DrawOp::Polyline { points, width: 3.0, color });
        }
    }
}

fn paint_curve(layer: &mut Layer, canvas: &Canvas) {
    let (area, descriptor) = (canvas.area, canvas.descriptor);
    let (part, view, selection, theme) = (canvas.scene.part, &canvas.scene.view, canvas.scene.selection, canvas.scene.theme);
    let (left_tick, right_tick) = canvas.tick_range();
    let default_height = canvas.value_y(descriptor.default_value).round();
    let (x3, x4) = (view.x(left_tick).round(), view.x(right_tick).round());
    dashed_line(layer, area, x3, x4, default_height, canvas.faded(theme.neutral_accent));
    let accent = canvas.faded(theme.accent1);
    // `lPenSelected`: segments with both ends inside the curve selection use the second accent.
    let selected = selection.has_value(Some(&descriptor.abbr));
    let pen_color = |tick1: i32, tick2: i32| {
        let inside = |tick: i32| selection.start_point.0 <= tick && tick <= selection.end_point.0;
        if selected && inside(tick1) && inside(tick2) {
            canvas.faded(theme.accent2)
        } else {
            accent
        }
    };
    let l_tick = (left_tick / 5.0).floor() as i32 * 5;
    let r_tick = (right_tick / 5.0).ceil() as i32 * 5;
    let curve_object = part.curves.iter().find(|curve| curve.abbr == descriptor.abbr);
    paint_curve_points(layer, canvas, default_height, &pen_color, (l_tick, r_tick));
    // The original returns before both while the part has no curve of this expression.
    let Some(curve) = curve_object else {
        return;
    };
    if !canvas.shadow {
        paint_real_curve(layer, canvas, curve, (l_tick, r_tick));
    }
    paint_driven_curve(layer, canvas, (l_tick as f64, r_tick as f64));
}

/// The drawn curve: a line between its points, thick where off the default, and its fill.
fn paint_curve_points(layer: &mut Layer, canvas: &Canvas, default_height: f32, pen_color: &dyn Fn(i32, i32) -> Rgba, (l_tick, r_tick): (i32, i32)) {
    let (area, descriptor) = (canvas.area, canvas.descriptor);
    let (part, view, selection) = (canvas.scene.part, &canvas.scene.view, canvas.scene.selection);
    let (left_tick, right_tick) = canvas.tick_range();
    let range = descriptor.max - descriptor.min;
    let accent = canvas.faded(canvas.scene.theme.accent1);
    let line = |layer: &mut Layer, points: Vec<(f32, f32)>, width: f32, color: Rgba| {
        let points = points.into_iter().map(|(x, y)| (area.x + x, area.y + y)).collect();
        layer.ops.push(DrawOp::Polyline { points, width, color });
    };
    let curve = part.curves.iter().find(|curve| curve.abbr == descriptor.abbr).filter(|curve| !curve.xs.is_empty());
    let (xs, ys) = selection.whole_curve_and_selection(&descriptor.abbr, curve);
    if curve.is_none() {
        let ticks: Vec<i32> = std::iter::once(left_tick as i32).chain(xs).chain(std::iter::once(right_tick as i32)).collect();
        for pair in ticks.windows(2) {
            let (x1, x2) = (view.x(pair[0] as f64).round(), view.x(pair[1] as f64).round());
            horizontal_line(layer, area, x1, x2, default_height, pen_color(pair[0], pair[1]));
        }
        return;
    }
    let value_y = |value: f32| default_height - area.h * (value - descriptor.default_value) / range;
    let mut fill = vec![];
    let start = xs.partition_point(|&x| x < l_tick).max(0) as isize - 1;
    let mut index = start;
    while (index as usize) < xs.len() || index < 0 {
        let (tick1, value1) = if index < 0 {
            (l_tick, descriptor.default_value)
        } else {
            (xs[index as usize], ys[index as usize] as f32)
        };
        let last = index >= 0 && index as usize == xs.len() - 1;
        let (tick2, value2) = if last {
            (r_tick, descriptor.default_value)
        } else {
            (xs[(index + 1) as usize], ys[(index + 1) as usize] as f32)
        };
        let (x1, y1) = (view.x(tick1 as f64), value_y(value1));
        let (x2, y2) = (view.x(tick2 as f64), value_y(value2));
        if fill.is_empty() {
            fill.push((x1, default_height));
            fill.push((x1, y1));
        }
        fill.push((x2, y2));
        let at_default = value1 == descriptor.default_value && value2 == descriptor.default_value;
        line(layer, vec![(x1, y1), (x2, y2)], if at_default { 1.0 } else { 3.0 }, pen_color(tick1, tick2));
        if tick2 >= r_tick || last {
            fill.push((x2, default_height));
            break;
        }
        index += 1;
    }
    if !fill.is_empty() {
        let mut color = accent;
        color.a *= 0.2;
        let points = fill.into_iter().map(|(x, y)| (area.x + x, area.y + y)).collect();
        layer.ops.push(DrawOp::Polygon { points, color });
    }
}

/// The index ranges of the rendered curve to draw from `l_tick` to `r_tick`: each run of at
/// least two values, which a negative value ends.
fn real_curve_runs(real_xs: &[i32], real_ys: &[i32], (l_tick, r_tick): (i32, i32)) -> Vec<std::ops::Range<usize>> {
    let begin = real_xs.partition_point(|&x| x < l_tick).saturating_sub(1);
    let end = real_xs.partition_point(|&x| x < r_tick).min(real_ys.len());
    let mut runs = vec![];
    let mut offset = begin;
    while offset < end {
        let start = (offset..end).find(|&i| real_ys[i] >= 0).unwrap_or(end);
        let stop = (start..end).find(|&i| real_ys[i] < 0).unwrap_or(end);
        if stop - start >= 2 {
            runs.push(start..stop);
        }
        offset = stop;
    }
    runs
}

/// `ShowRealCurve`: what the renderer made of the curve, from 0 at the bottom to 1000 at the top,
/// filled with `RealCurveFillBrush` and outlined with `RealCurvePen`.
fn paint_real_curve(layer: &mut Layer, canvas: &Canvas, curve: &UCurve, ticks: (i32, i32)) {
    let (area, view) = (canvas.area, &canvas.scene.view);
    let accent = canvas.scene.theme.accent1;
    // Both brushes have `Opacity="0.25"`; the fill fades to `Transparent`, which is white.
    let fill = (Rgba { a: accent.a * 0.25, ..accent }, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.0 });
    let stroke = Rgba { a: accent.a * 0.25, ..accent };
    for run in real_curve_runs(&curve.real_xs, &curve.real_ys, ticks) {
        let points: Vec<(f32, f32)> = run
            .map(|i| (view.x(curve.real_xs[i] as f64), area.h * (1.0 - curve.real_ys[i] as f32 / 1000.0)))
            .map(|p| canvas.at(p))
            .collect();
        let (first_x, last_x) = (points[0].0, points[points.len() - 1].0);
        let bottom = area.y + area.h;
        let outline = std::iter::once((first_x, bottom)).chain(points.iter().copied()).chain(std::iter::once((last_x, bottom))).collect();
        layer.v_gradient_polygon(outline, fill);
        // `DashStyle.Dash` at thickness 2: 4 on, 4 off.
        let stroked: Vec<(f64, f64)> = points.iter().map(|&(x, y)| (x as f64, y as f64)).collect();
        for dash in pitch_draw::dashes(&stroked, 4.0, 4.0) {
            layer.polyline(dash.into_iter().map(|(x, y)| (x as f32, y as f32)).collect(), 2.0, stroke);
        }
    }
}

/// The ticks and values of a driven curve from `left_tick` to `right_tick`, its values on the
/// 5 tick pitch grid from `start`.
fn driven_curve_points(start: i32, values: &[f32], (left_tick, right_tick): (f64, f64)) -> Vec<(i32, f32)> {
    let first = ((left_tick - start as f64) / 5.0).max(0.0) as usize;
    let end = (values.len() as f64).min((right_tick - start as f64) / 5.0 + 1.0).max(0.0) as usize;
    (first..end).map(|i| (start + i as i32 * 5, values[i])).collect()
}

/// `DrawDrivenCurve`: what the track's expression graph drives this curve to.
fn paint_driven_curve(layer: &mut Layer, canvas: &Canvas, (left_tick, right_tick): (f64, f64)) {
    let part = canvas.scene.part;
    for phrase in canvas.scene.phrases {
        let Some(values) = phrase.driven_curves.as_ref().and_then(|curves| curves.get(&canvas.descriptor.abbr)) else {
            continue;
        };
        if (phrase.position - part.position) as f64 > right_tick || ((phrase.end - part.position) as f64) < left_tick {
            continue;
        }
        let start = phrase.position - phrase.leading - part.position;
        let points: Vec<(f32, f32)> = driven_curve_points(start, values, (left_tick, right_tick))
            .into_iter()
            .map(|(tick, value)| (canvas.scene.view.x(tick as f64), canvas.value_y(value)))
            .collect();
        canvas.driven_line(layer, &points);
    }
}

/// `DrivenPhonemeValues`: the values the expression graph drives, by phoneme position in the part.
fn driven_phoneme_values(phrases: &[Arc<RenderPhrase>], part_position: i32, abbr: &str) -> HashMap<i32, f32> {
    let mut values = HashMap::new();
    for phrase in phrases {
        for phone in &phrase.phones {
            if let Some(&value) = phone.driven_expressions.as_ref().and_then(|driven| driven.get(abbr)) {
                values.insert(phrase.position - part_position + phone.position, value);
            }
        }
    }
    values
}

/// The numerical and option expressions of the phonemes, with the values the graph drives.
fn paint_phoneme_expressions(layer: &mut Layer, canvas: &Canvas) {
    let (area, descriptor, scene) = (canvas.area, canvas.descriptor, canvas.scene);
    let (part, view, theme) = (scene.part, &scene.view, scene.theme);
    let Some(track) = scene.project.tracks.get(part.track_no) else {
        return;
    };
    let (left_tick, right_tick) = canvas.tick_range();
    let is_numerical = descriptor.kind == UExpressionType::Numerical;
    if is_numerical {
        let (x1, x2) = (view.x(left_tick).round(), view.x(right_tick).round());
        let default_height = canvas.value_y(descriptor.default_value).round();
        dashed_line(layer, area, x1, x2, default_height, canvas.faded(theme.neutral_accent_semi));
    }
    let driven = driven_phoneme_values(scene.phrases, part.position, &descriptor.abbr);
    let options = descriptor.options.as_deref().unwrap_or_default();
    let option_height = if options.is_empty() { 0.0 } else { area.h / options.len() as f32 };
    let option_y = |i: usize| option_height * ((options.len() - 1 - i) as f32 + 0.5);
    for phoneme in &part.phonemes {
        if phoneme.error {
            continue;
        }
        let Some(parent) = phoneme.parent else {
            continue;
        };
        if phoneme.position as f64 >= right_tick || phoneme.end() as f64 <= left_tick {
            continue;
        }
        let Some(note) = part.notes.get(parent) else {
            continue;
        };
        let Some(leading) = part.notes.get(note.extends.unwrap_or(parent)) else {
            continue;
        };
        let accent = if scene.selected_notes.contains(&note.id) { theme.accent2 } else { theme.accent1 };
        let brush = canvas.faded(accent);
        let (value, overridden) = phoneme.get_expression(&track.exp_table, leading, &descriptor.abbr);
        let x1 = view.x(phoneme.position as f64).round();
        let x2 = view.x(phoneme.end() as f64).round();
        if is_numerical {
            if let Some(&driven_value) = driven.get(&phoneme.position) {
                let y = canvas.value_y(driven_value);
                canvas.driven_line(layer, &[(x1, y), (x1.max(x2), y)]);
            }
            let value_height = canvas.value_y(value).round();
            let zero_height = canvas.value_y(0.0).round();
            let fill_opacity = if overridden { 0.2 } else { 0.1 };
            let fill = Rect::new(x1, zero_height.min(value_height), (x1.max(x2) - x1).max(0.0), (zero_height - value_height).abs());
            layer.rect(offset(area, fill), Rgba { a: brush.a * fill_opacity, ..brush });
            // 3 px pens with flat caps: up from the zero line, then along the value.
            let (v_top, v_bottom) = ((zero_height + 0.5).min(value_height + 3.0), (zero_height + 0.5).max(value_height + 3.0));
            layer.rect(offset(area, Rect::new(x1 - 1.0, v_top, 3.0, v_bottom - v_top)), brush);
            layer.rect(offset(area, Rect::new(x1 + 3.0, value_height - 1.5, (x2 - x1 - 3.0).max(0.0), 3.0)), brush);
            let point_fill = if overridden { brush } else { canvas.faded(theme.background) };
            circle(layer, canvas.at((x1 + 0.5, value_height)), 2.5, Some(point_fill), (3.0, brush));
        } else {
            for i in 0..options.len() {
                let center = canvas.at((x1 + 4.5, option_y(i)));
                if value as i32 == i as i32 {
                    if overridden {
                        circle(layer, center, 2.5, Some(brush), (0.0, brush));
                    }
                    circle(layer, center, 4.5, None, (3.0, brush));
                } else {
                    circle(layer, center, 4.5, None, (1.0, canvas.faded(theme.neutral_accent_semi)));
                }
            }
        }
    }
    if !is_numerical {
        let text_height = crate::theme::line_height(OPTION_FONT_SIZE);
        for (i, option) in options.iter().enumerate() {
            let text = if option.is_empty() { "\"\"".to_string() } else { option.clone() };
            let y = (option_y(i) - text_height * 0.5).round();
            let width = (scene.measure)(&text, OPTION_FONT_SIZE);
            // The 1 px pen of the box lies half outside it.
            let label = Rect::new(OPTION_LABEL_X - 4.0 - 0.5, y - 0.5 - 0.5, width + 8.0 + 1.0, text_height + 2.0 + 1.0);
            layer.bordered(offset(area, label), canvas.faded(theme.background), 4.0, 1.0, canvas.faded(theme.neutral_accent_semi));
            layer.text(area.x + OPTION_LABEL_X, area.y + y, text, OPTION_FONT_SIZE, canvas.faded(theme.foreground));
        }
    }
}

const OPTION_FONT_SIZE: f32 = 12.0;
const OPTION_LABEL_X: f32 = 12.0;

fn offset(area: Rect, rect: Rect) -> Rect {
    Rect::new(area.x + rect.x, area.y + rect.y, rect.w, rect.h)
}

/// An `EllipseGeometry` of `radius` about `center`, its pen centred on the outline.
fn circle(layer: &mut Layer, (cx, cy): (f32, f32), radius: f32, fill: Option<Rgba>, (pen, pen_color): (f32, Rgba)) {
    let outer = radius + pen / 2.0;
    let rect = Rect::new(cx - outer, cy - outer, 2.0 * outer, 2.0 * outer);
    let fill = fill.unwrap_or(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
    layer.ops.push(DrawOp::Quad { rect, color: fill, radius: gpui::Corners::all(outer), border: (pen > 0.0).then_some((pen, pen_color)) });
}

/// A 1 px pen centred on a whole-pixel boundary, as Avalonia draws it: half covering the pixel
/// rows above and below. gpui snaps strokes and quads to whole rows, so each row gets half
/// the alpha.
fn horizontal_line(layer: &mut Layer, area: Rect, x0: f32, x1: f32, y: f32, mut color: Rgba) {
    color.a *= 0.5;
    for row in [y - 1.0, y] {
        layer.rect(Rect::new(area.x + x0, area.y + row, x1 - x0, 1.0), color);
    }
}

/// A 1 px `DashStyle(4, 4)` line along a row.
fn dashed_line(layer: &mut Layer, area: Rect, x0: f32, x1: f32, y: f32, color: Rgba) {
    let mut x = x0;
    while x < x1 {
        horizontal_line(layer, area, x, (x + DASH).min(x1), y, color);
        x += 2.0 * DASH;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_dropdown_column_is_as_wide_as_its_widest_item() {
        let mut labels = vec!["ab".to_string(); 16];
        labels[3] = "a".repeat(100);
        labels.push("abc".to_string());
        let measure = |text: &str, _: f32| text.len() as f32;

        let dropdown = Dropdown::new(Rect::new(0.0, 400.0, 60.0, 200.0), 0, &labels, &measure);

        assert_eq!(dropdown.rect.w, 116.0 + 60.0);
        assert_eq!(dropdown.rect.h, 320.0);
        assert_eq!(dropdown.item_at(dropdown.rect.x + 120.0, dropdown.rect.y + 5.0), Some(16));
    }

    #[test]
    fn the_rendered_curve_draws_each_run_of_two_or_more_values_from_before_the_view() {
        let xs = [0, 5, 10, 15, 20, 25, 30, 35];
        let ys = [100, 200, -1, 300, -1, 400, 500, 600];

        let runs = real_curve_runs(&xs, &ys, (12, 35));

        assert_eq!(runs, vec![5..7]);
        assert!(real_curve_runs(&xs, &ys, (12, 30)).is_empty());
        assert_eq!(real_curve_runs(&xs, &ys, (0, 40)), vec![0..2, 5..8]);
    }

    #[test]
    fn a_driven_curve_is_sampled_every_five_ticks_inside_the_view() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];

        let points = driven_curve_points(-10, &values, (0.0, 12.0));

        assert_eq!(points, vec![(0, 3.0), (5, 4.0), (10, 5.0)]);
    }

    #[test]
    fn a_driven_curve_starting_after_the_view_is_drawn_from_its_start() {
        let values = [1.0, 2.0];

        let points = driven_curve_points(100, &values, (0.0, 1000.0));

        assert_eq!(points, vec![(100, 1.0), (105, 2.0)]);
    }

    #[test]
    fn a_masked_curve_draws_one_line_per_run_and_nothing_between_them() {
        let descriptor = UExpressionDescriptor::masked_curve("tension", "tenc", 0.0, 100.0, 0.0);
        let mut part = UVoicePart::default();
        part.masked_curves.push(openutau_core::ustx::UMaskedCurve {
            abbr: "tenc".to_string(),
            runs: vec![
                openutau_core::ustx::UMaskedRun { x: 0, ys: vec![0.0, 50.0, 100.0] },
                openutau_core::ustx::UMaskedRun { x: 100, ys: vec![50.0] },
            ],
        });
        let view = CurveView { tick_offset: 0.0, tick_width: 1.0 };
        let mut layer = Layer::default();

        paint_masked_curve(&mut layer, Rect::new(0.0, 0.0, 500.0, 100.0), &part, &descriptor, &view, (-480.0, 980.0), gpui::rgb(0x4EA6EA));

        let lines: Vec<&Vec<(f32, f32)>> = layer.ops.iter().filter_map(|op| match op {
            DrawOp::Polyline { points, .. } => Some(points),
            _ => None,
        }).collect();
        assert_eq!(lines, vec![&vec![(0.0, 100.0), (5.0, 50.0), (10.0, 0.0)], &vec![(100.0, 50.0), (101.0, 50.0)]]);
    }
}
