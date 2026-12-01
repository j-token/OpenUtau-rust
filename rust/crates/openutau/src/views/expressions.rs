//! The expressions row of PianoRoll.axaml: the `ExpSelector` column with its settings button,
//! the curve tool `ListBox`, and the secondary and primary `ExpressionCanvas` for curves.

use gpui::Rgba;
use openutau_core::ustx::{CurveSelection, UExpressionDescriptor, UExpressionType, UProject, UVoicePart};

use crate::piano_roll_icons::{self as glyphs, Glyph};
use crate::theme::Theme;
use crate::views::paint::{DrawList, DrawOp, Layer, Rect};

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

/// The selector whose name `TextBlock` is at the point: the row right of the drop-down glyph,
/// whose `ComboBox` part opens the list instead.
pub fn selector_at(column: Rect, x: f32, y: f32) -> Option<usize> {
    let selector_area = Rect::new(column.x, column.y, SELECTOR_SIZE.0, column.h - SETTINGS_ROW);
    if !selector_area.contains(x, y) || x < column.x + GLYPH_BOX.0 + GLYPH_BOX.2 {
        return None;
    }
    let index = ((y - column.y) / SELECTOR_SIZE.1) as usize;
    (index < SELECTOR_COUNT).then_some(index)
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

/// The secondary canvas, then the primary one over it.
pub fn paint_curves(
    layer: &mut Layer,
    area: Rect,
    project: &UProject,
    part: &UVoicePart,
    view: &CurveView,
    selection: &CurveSelection,
    theme: &Theme,
) {
    let Some(track) = project.tracks.get(part.track_no) else {
        return;
    };
    let key = |index: i32| usize::try_from(index).ok().and_then(|index| selector_abbr(project, index));
    let primary = key(project.exp_primary);
    let secondary = key(project.exp_secondary).filter(|abbr| Some(*abbr) != primary);
    for (abbr, opacity) in [(secondary, SECONDARY_OPACITY), (primary, 1.0)] {
        let Some(descriptor) = abbr.and_then(|abbr| track.try_get_exp_descriptor(&project.expressions, abbr)) else {
            continue;
        };
        if descriptor.max <= descriptor.min {
            continue;
        }
        paint_canvas(layer, area, part, descriptor, view, selection, theme, opacity);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_canvas(
    layer: &mut Layer,
    area: Rect,
    part: &UVoicePart,
    descriptor: &UExpressionDescriptor,
    view: &CurveView,
    selection: &CurveSelection,
    theme: &Theme,
    opacity: f32,
) {
    let faded = |mut color: Rgba| {
        color.a *= opacity;
        color
    };
    let left_tick = view.tick_offset - MARGIN_TICKS;
    let right_tick = view.tick_offset + area.w as f64 / view.tick_width + MARGIN_TICKS;
    let range = descriptor.max - descriptor.min;
    let default_height = (area.h - area.h * (descriptor.default_value - descriptor.min) / range).round();
    let (x3, x4) = (view.x(left_tick).round(), view.x(right_tick).round());
    match descriptor.kind {
        UExpressionType::Curve => {}
        UExpressionType::Numerical => {
            dashed_line(layer, area, x3, x4, default_height, faded(theme.neutral_accent_semi));
            return;
        }
        _ => return,
    }
    dashed_line(layer, area, x3, x4, default_height, faded(theme.neutral_accent));
    let accent = faded(theme.accent1);
    // `lPenSelected`: segments with both ends inside the curve selection use the second accent.
    let selected = selection.has_value(Some(&descriptor.abbr));
    let pen_color = |tick1: i32, tick2: i32| {
        let inside = |tick: i32| selection.start_point.0 <= tick && tick <= selection.end_point.0;
        if selected && inside(tick1) && inside(tick2) {
            faded(theme.accent2)
        } else {
            accent
        }
    };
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
    let l_tick = (left_tick / 5.0).floor() as i32 * 5;
    let r_tick = (right_tick / 5.0).ceil() as i32 * 5;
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
